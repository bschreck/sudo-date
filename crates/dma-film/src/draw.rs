//! Implements 14:2:1x, 13:14:1f, 13:14:2, 13:14:2a, 13:14:2b, 13:14:2c, 13:14:2d, 13:14:3b, 13:14:3i, 13:14:8f: `draw::Cpu`, the
//! compositor in plain Rust. It draws a `FrameState` from two seats' atlases and a scene pack the way
//! `dma_studio.date.render.frame` draws the same state, step for step and with that renderer's arithmetic
//! (`cv`): the face (pupils, lids, brows, mouth) on the head at drawing resolution, the head turned about the chin
//! and laid on the body, the figure bent from its table line and resampled once onto the 2x canvas, the lap
//! matched to the body, the shade under the table, the table with the front layers' shadow, the candle, the rim
//! light (13:14:3b, from this frame's outline), the front and over-head layers, and Pillow's Lanczos reduction. Only the
//! figures' boxes are drawn each frame: the rest of the canvas and of its reduction are kept from the scene.
//! `draw::Gpu` (`draw/gpu.rs`, 13:14:10j) draws the same frames on a GPU; `Backend` is the one a date is drawn with.

use crate::atlas::{Character, Eye, Pose, Scene};
use crate::caption::Captioner;
use crate::cv::{self, Rect, Rgba, Taps};
use anyhow::{Result, anyhow};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};

mod gpu;
pub use gpu::Gpu;

pub const W: usize = 1280;
pub const H: usize = 720;
pub const SS: usize = 2;
pub const CW: usize = W * SS;
pub const CH: usize = H * SS;
const PAD: i64 = 16; // canvas px around the box a figure's layers can reach (`render.PAD`)
const REACH: f32 = 60.0; // `life.REACH`
const CHEST: f32 = 220.0; // `life.CHEST`
const TABLE_C: (f64, f64) = (640.0, 582.0); // `take3.TABLE`
const TABLE_R: (f64, f64) = (462.0, 60.0);
const TABLE_RIM: f64 = 26.0;
const LAP_SIDE: usize = 3;
const INK: [u8; 3] = [40, 39, 40];
const RIM_MARGIN: i32 = 32;
const BODY_RIM: f64 = 0.32;
const FRONT_RIM: f64 = 0.22;

/// One character's state in one frame: what `render.frame` decides before it draws (13:14:1f).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CharState {
    /// The drawing shown (a pose or an in-between).
    pub pose: String,
    /// Degrees the torso is bent toward screen right, and the breath's lift (5:4:21k).
    pub lean: f64,
    pub lift: f64,
    /// Degrees the head is turned about the chin (counter-clockwise on screen), and screen px it dips.
    pub rot: f64,
    pub drop: f64,
    /// Pupil offset in drawing px.
    pub look: [f64; 2],
    /// 0 open, 0.45, 0.6 (sipping) or 1 shut.
    pub lid: f64,
    /// Drawing px the brows rise.
    pub brow: f64,
    /// closed, small, wide, O or smile.
    pub mouth: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct CaptionState {
    pub name: String,
    pub lines: Vec<String>,
}

/// A frame: each seat's state ("ada" the left seat, "bram" the right) and the caption page, if any.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct FrameState {
    pub chars: BTreeMap<String, CharState>,
    #[serde(default)]
    pub caption: Option<CaptionState>,
}

/// Seat names in drawing order (left, right): the Python renderer's slot names.
pub const SEATS: [&str; 2] = ["ada", "bram"];

/// A frame's picture (1280x720 RGB) and the boxes of it drawn for that frame (13:14:8b).
pub type Drawn = (Vec<u8>, Vec<[usize; 4]>);

/// The compositor a whole date is drawn with (13:14:1f, 13:14:7e): `draw::Cpu`, or `draw::Gpu` with the CPU's own
/// art and boxes. Never mixed inside one video.
#[allow(clippy::large_enum_variant)] // one a process
pub enum Backend {
    Cpu(Cpu),
    Gpu(Box<Gpu>),
}

impl Backend {
    /// The backend `DMA_FILM_BACKEND` names (`cpu`, the default, or `gpu`; 13:14:1f). With `gpu` and no adapter
    /// to be had the date is drawn on the CPU instead, said on standard error (13:14:7e), unless
    /// `DMA_FILM_GPU_REQUIRED` is set.
    /// `DMA_FILM_GPU_SLOTS` (default 6) is how many frames the GPU has in flight.
    pub fn from_env(cpu: Cpu) -> Result<Backend> {
        let want = std::env::var("DMA_FILM_BACKEND").unwrap_or_else(|_| "cpu".into());
        match want.as_str() {
            "cpu" => Ok(Backend::Cpu(cpu)),
            "gpu" => {
                let slots = std::env::var("DMA_FILM_GPU_SLOTS")
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .unwrap_or(6);
                match Gpu::new(cpu, slots) {
                    Ok(g) => Ok(Backend::Gpu(Box::new(g))),
                    Err((_, e)) if std::env::var_os("DMA_FILM_GPU_REQUIRED").is_some() => {
                        Err(e.context("DMA_FILM_GPU_REQUIRED is set"))
                    }
                    Err((cpu, e)) => {
                        eprintln!("  no GPU ({e:#}); drawing on the CPU");
                        Ok(Backend::Cpu(cpu))
                    }
                }
            }
            _ => Err(anyhow!("DMA_FILM_BACKEND is cpu or gpu, not {want:?}")),
        }
    }

    /// `cpu`, or `gpu` with the adapter drawing.
    pub fn name(&self) -> String {
        match self {
            Backend::Cpu(_) => "cpu".into(),
            Backend::Gpu(g) => format!("gpu: {}", g.adapter),
        }
    }

    /// The `draw::Cpu` holding the date's art (the GPU's own copy of it lives on the GPU).
    pub fn cpu(&self) -> &Cpu {
        match self {
            Backend::Cpu(c) => c,
            Backend::Gpu(g) => g.cpu(),
        }
    }

    pub fn scene(&self) -> &Scene {
        self.cpu().scene()
    }

    pub fn cast(&self) -> [&Character; 2] {
        self.cpu().cast()
    }

    /// Frames drawn at a time for the best speed.
    pub fn batch(&self) -> usize {
        match self {
            Backend::Cpu(_) => 32,
            Backend::Gpu(g) => g.slots() * 8,
        }
    }

    /// The pictures of `states` in order, with the boxes drawn in each.
    pub fn draw_many(&self, states: &[FrameState]) -> Result<Vec<Drawn>> {
        match self {
            Backend::Cpu(c) => states.par_iter().map(|s| c.draw(s)).collect(),
            Backend::Gpu(g) => g.draw_many(states),
        }
    }
}

/// One eye in one frame (`take3.draw_face`'s pupils, highlight and lid).
struct EyeDraw<'a> {
    pb: [i32; 4],
    hb: [i32; 4],
    pm: &'a crate::atlas::Mask,
    hm: &'a crate::atlas::Mask,
    lid: Option<&'a Rgba>,
}

impl EyeDraw<'_> {
    /// The colour the eye puts at (`lx`, `ly`) of its box, if any: the highlight or the pupil inside the eye's clip,
    /// and the lid over both.
    #[inline]
    fn at(&self, e: &Eye, lx: usize, ly: usize) -> Option<[u8; 3]> {
        let (xi, yi) = (lx as i32, ly as i32);
        let mut la: Option<[u8; 3]> = None;
        if e.hull.get(xi, yi) {
            if self.hm.get(xi - self.hb[0], yi - self.hb[1]) {
                la = Some([255, 255, 255]);
            } else if self.pm.get(xi - self.pb[0], yi - self.pb[1]) {
                la = Some(INK);
            }
        }
        if let Some(l) = self.lid {
            let p = l.at(lx, ly);
            if p[3] != 0 {
                la = Some([p[0], p[1], p[2]]);
            }
        }
        la
    }
}

/// How far each canvas pixel of a figure's box follows a lean (`g`) and a breath (`b`), in drawing px
/// (`render.field_of`).
struct Field {
    x0: i32,
    x1: i32,
    g: Vec<f32>,
    b: Vec<f32>,
    along: (f64, f64),
    away: (f64, f64),
    gmax: f32,
    bmax: f32,
}

/// A float field over a canvas box (the rim's band and the direction its outline faces, 13:14:3b).
struct RimField {
    r: Rect,
    band: Vec<f32>,
    gx: Vec<f32>,
    gy: Vec<f32>,
}

impl RimField {
    #[inline]
    fn at(&self, x: f32, y: f32) -> Option<(f32, f32, f32)> {
        let ix = x.round() as i32 - self.r.x0;
        let iy = y.round() as i32 - self.r.y0;
        if ix < 0 || iy < 0 || ix as usize >= self.r.w() || iy as usize >= self.r.h() {
            return None;
        }
        let i = iy as usize * self.r.w() + ix as usize;
        if self.band[i] <= 0.0 {
            return None;
        }
        Some((self.band[i], self.gx[i], self.gy[i]))
    }
}

/// The parts of one pose that never move on the canvas, made when the date's art is loaded.
struct PosePrep {
    ty: f64,
    lap: Rgba,
    front: Rgba,
    shadow: Option<(Rect, Vec<f32>)>,
}

struct Figure {
    ch: Character,
    s: f64,
    tx: f64,
    field: Field,
    poses: HashMap<String, PosePrep>,
}

/// One figure's moving layers in one frame.
struct FigFrame<'a> {
    prep: &'a PosePrep,
    body: Rgba,
    /// the front layer with this frame's rim
    front: Rgba,
    over: Option<Rgba>,
    lap: Rgba,
}

pub struct Cpu {
    scene: Scene,
    figs: Vec<Figure>,
    base: Vec<u8>,
    small: Vec<u8>,
    tx: Taps,
    ty: Taps,
    captioner: Option<Captioner>,
    /// 14:2:1x: draw only this seat's figure (a confessional clip); the other seat's state is planned but unseen.
    solo: Option<usize>,
}

fn canvas() -> Rect {
    Rect {
        x0: 0,
        y0: 0,
        x1: CW as i32,
        y1: CH as i32,
    }
}

impl Cpu {
    /// The renderer for one date: its scene and the characters in the left and right seats.
    pub fn new(
        scene: Scene,
        left: Character,
        right: Character,
        captioner: Option<Captioner>,
    ) -> Result<Cpu> {
        if scene.w != CW || scene.h != CH {
            return Err(anyhow!(
                "the scene pack is {}x{}, not the {CW}x{CH} canvas",
                scene.w,
                scene.h
            ));
        }
        let figs: Vec<Figure> = [left, right]
            .into_par_iter()
            .map(|ch| Figure::new(ch, &scene))
            .collect::<Result<Vec<_>>>()?;
        let tx = Taps::new(CW, W);
        let ty = Taps::new(CH, H);
        // the canvas where no figure reaches: the plate under the shade, the table, the candle
        let mut base = vec![0u8; CW * CH * 3];
        base.par_chunks_mut(CW * 3)
            .enumerate()
            .for_each(|(y, row)| {
                for x in 0..CW {
                    let i = y * CW + x;
                    let mut c = [scene.bg[i * 3], scene.bg[i * 3 + 1], scene.bg[i * 3 + 2]];
                    for k in 0..3 {
                        c[k] = (c[k] as f32 * scene.under_k[i * 3 + k]) as u8;
                    }
                    cv::over_opaque(&mut c, scene.table.at(x, y));
                    cv::over_opaque(&mut c, scene.candle.at(x, y));
                    row[x * 3..x * 3 + 3].copy_from_slice(&c);
                }
            });
        let mut small = vec![0u8; W * H * 3];
        {
            let b = &base;
            small
                .par_chunks_mut(W * 3 * 32)
                .enumerate()
                .for_each(|(k, part)| {
                    let y0 = k * 32;
                    let y1 = y0 + part.len() / (W * 3);
                    let get = |x: usize, y: usize| {
                        let i = (y * CW + x) * 3;
                        [b[i], b[i + 1], b[i + 2]]
                    };
                    cv::reduce_rgb(&get, &tx, &ty, part, W, (0, W), (y0, y1));
                });
        }
        Ok(Cpu {
            scene,
            figs,
            base,
            small,
            tx,
            ty,
            captioner,
            solo: None,
        })
    }

    /// 14:2:1x: the same renderer drawing only `seat`'s figure (none: both).
    pub fn solo(mut self, seat: Option<usize>) -> Cpu {
        self.solo = seat.filter(|&s| s < 2);
        self
    }

    pub fn scene(&self) -> &Scene {
        &self.scene
    }

    /// The characters in the left and right seats.
    pub fn cast(&self) -> [&Character; 2] {
        [&self.figs[0].ch, &self.figs[1].ch]
    }

    /// The 1280x720 RGB picture of one frame.
    pub fn frame(&self, st: &FrameState) -> Result<Vec<u8>> {
        Ok(self.draw(st)?.0)
    }

    /// The picture and the boxes of it that were drawn for this frame (1280x720 px, `[x0, y0, x1, y1)`): the
    /// figures' and, when there is one, the caption panel's. Every other pixel is the scene's own (13:14:8b).
    pub fn draw(&self, st: &FrameState) -> Result<(Vec<u8>, Vec<[usize; 4]>)> {
        let mut boxes = Vec::new();
        let mut ff = Vec::with_capacity(2);
        for (fig, seat) in self.figs.iter().zip(SEATS) {
            let cs = st
                .chars
                .get(seat)
                .ok_or_else(|| anyhow!("the frame has no state for seat {seat}"))?;
            ff.push(fig.frame(cs, &self.scene)?);
        }
        if let Some(k) = self.solo {
            ff = vec![ff.swap_remove(k)];
        }
        // the box that changes: every moving or pose-dependent layer, and the table's shadow under the fronts
        let mut r = Rect::EMPTY;
        for f in &ff {
            r = r
                .union(f.body.visible())
                .union(f.lap.visible())
                .union(f.front.visible());
            if let Some(o) = &f.over {
                r = r.union(o.visible());
            }
            if let Some((sr, _)) = &f.prep.shadow {
                r = r.union(*sr);
            }
        }
        let mut out = self.small.clone();
        if !r.is_empty() {
            let rr = r.grow(8).clip(canvas());
            let buf = self.compose(&ff, rr);
            let (ox0, ox1) = self
                .tx
                .touching(r.x0.max(0) as usize, r.x1.min(CW as i32) as usize);
            let (oy0, oy1) = self
                .ty
                .touching(r.y0.max(0) as usize, r.y1.min(CH as i32) as usize);
            boxes.push([ox0, oy0, ox1, oy1]);
            let base = &self.base;
            let rw = rr.w();
            let get = |x: usize, y: usize| -> [u8; 3] {
                let (xi, yi) = (x as i32, y as i32);
                if xi >= rr.x0 && xi < rr.x1 && yi >= rr.y0 && yi < rr.y1 {
                    let j = ((yi - rr.y0) as usize * rw + (xi - rr.x0) as usize) * 3;
                    [buf[j], buf[j + 1], buf[j + 2]]
                } else {
                    let i = (y * CW + x) * 3;
                    [base[i], base[i + 1], base[i + 2]]
                }
            };
            out[oy0 * W * 3..oy1 * W * 3]
                .par_chunks_mut(W * 3 * 32)
                .enumerate()
                .for_each(|(k, part)| {
                    let y0 = oy0 + k * 32;
                    let y1 = y0 + part.len() / (W * 3);
                    cv::reduce_rgb(&get, &self.tx, &self.ty, part, W, (ox0, ox1), (y0, y1));
                });
        }
        if let (Some(cap), Some(c)) = (&self.captioner, &st.caption) {
            boxes.push(cap.draw(&mut out, W, H, &c.name, &c.lines));
        }
        Ok((out, boxes))
    }

    /// The 2x canvas over `rr`: `render.frame`'s layers in its order.
    fn compose(&self, ff: &[FigFrame], rr: Rect) -> Vec<u8> {
        let rw = rr.w();
        let sc = &self.scene;
        let mut buf = vec![0u8; rw * rr.h() * 3];
        buf.par_chunks_mut(rw * 3)
            .enumerate()
            .for_each(|(ly, row)| {
                let y = rr.y0 + ly as i32;
                for lx in 0..rw {
                    let x = rr.x0 + lx as i32;
                    let i = y as usize * CW + x as usize;
                    let mut c = [sc.bg[i * 3], sc.bg[i * 3 + 1], sc.bg[i * 3 + 2]];
                    for f in ff {
                        cv::over_opaque(&mut c, &f.lap.get(x, y));
                    }
                    for k in 0..3 {
                        c[k] = (c[k] as f32 * sc.under_k[i * 3 + k]) as u8;
                    }
                    let t = sc.table.at(x as usize, y as usize);
                    if t[3] != 0 {
                        let mut shade = 1.0f32;
                        for f in ff {
                            if let Some((sr, sv)) = &f.prep.shadow
                                && x >= sr.x0
                                && x < sr.x1
                                && y >= sr.y0
                                && y < sr.y1
                            {
                                shade *= sv[(y - sr.y0) as usize * sr.w() + (x - sr.x0) as usize];
                            }
                        }
                        let tt = [
                            (t[0] as f32 * shade) as u8,
                            (t[1] as f32 * shade) as u8,
                            (t[2] as f32 * shade) as u8,
                            t[3],
                        ];
                        cv::over_opaque(&mut c, &tt);
                    }
                    cv::over_opaque(&mut c, sc.candle.at(x as usize, y as usize));
                    for f in ff {
                        cv::over_opaque(&mut c, &f.body.get(x, y));
                    }
                    for f in ff {
                        cv::over_opaque(&mut c, &f.front.get(x, y));
                    }
                    for f in ff {
                        if let Some(o) = &f.over {
                            cv::over_opaque(&mut c, &o.get(x, y));
                        }
                    }
                    row[lx * 3..lx * 3 + 3].copy_from_slice(&c);
                }
            });
        buf
    }
}

/// `take2.to_screen` with no movement: a drawing-px cell put on the canvas, scaled by `s`, its origin at (`tx`, `ty`).
fn to_screen(cell: &Rgba, s: f64, tx: f64, ty: f64) -> Rgba {
    if cell.w == 0 {
        return Rgba::default();
    }
    let r = Rect {
        x0: (tx + s * (cell.x as f64 - 2.0)).floor() as i32,
        y0: (ty + s * (cell.y as f64 - 2.0)).floor() as i32,
        x1: (tx + s * (cell.x1() as f64 + 2.0)).ceil() as i32,
        y1: (ty + s * (cell.y1() as f64 + 2.0)).ceil() as i32,
    }
    .clip(canvas());
    if r.is_empty() {
        return Rgba::default();
    }
    cv::warp_affine(cell, [s, 0.0, tx, 0.0, s, ty], r)
}

/// `render.tuck_lap`: the lap cut at the table's front edge, its new sides outlined in its own outline colour.
fn tuck_lap(lap: &mut Rgba) {
    if lap.w == 0 {
        return;
    }
    let vis = lap.visible();
    if vis.is_empty() {
        return;
    }
    // the lap's own outline colour: the median of its first visible column
    let c0 = (vis.x0 - lap.x) as usize;
    let mut chans: [Vec<u8>; 3] = [Vec::new(), Vec::new(), Vec::new()];
    for ly in 0..lap.h {
        let p = lap.at(c0, ly);
        if p[3] > 0 {
            for k in 0..3 {
                chans[k].push(p[k]);
            }
        }
    }
    let ink: [u8; 3] = std::array::from_fn(|k| {
        let v = &mut chans[k];
        v.sort_unstable();
        let n = v.len();
        let m = if n % 2 == 1 {
            v[n / 2] as f64
        } else {
            (v[n / 2 - 1] as f64 + v[n / 2] as f64) / 2.0
        };
        m as u8
    });
    let (cx, cy) = TABLE_C;
    let (rx, ry) = TABLE_R;
    for lx in 0..lap.w {
        let x = lap.x + lx as i32;
        let xs = (x as f64 + 0.5) / SS as f64;
        let u = ((xs - cx).abs() / rx).clamp(0.0, 1.0);
        let edge = if (xs - cx).abs() < rx {
            cy + TABLE_RIM + ry * (1.0 - u * u).sqrt() - 2.0
        } else {
            0.0
        };
        for ly in 0..lap.h {
            let y = lap.y + ly as i32;
            #[allow(clippy::neg_cmp_op_on_partial_ord)]
            // as the Python mask: a NaN edge clears the row
            if !((y as f64 / SS as f64) < edge) {
                lap.at_mut(lx, ly)[3] = 0;
            }
        }
    }
    // where the cut left a side open, the side is outlined again (an erosion by a 1 x 13 row)
    let reach = LAP_SIDE * SS;
    let on: Vec<bool> = (0..lap.w * lap.h).map(|i| lap.px[i * 4 + 3] > 0).collect();
    for ly in 0..lap.h {
        for lx in 0..lap.w {
            if !on[ly * lap.w + lx] {
                continue;
            }
            let x = lap.x as i64 + lx as i64;
            let mut eroded = true;
            for d in -(reach as i64)..=(reach as i64) {
                let xx = x + d;
                let lxx = xx - lap.x as i64;
                let in_canvas = xx >= 0 && xx < CW as i64;
                let v = in_canvas
                    && lxx >= 0
                    && (lxx as usize) < lap.w
                    && on[ly * lap.w + lxx as usize];
                if !v {
                    eroded = false;
                    break;
                }
            }
            if !eroded {
                lap.at_mut(lx, ly)[..3].copy_from_slice(&ink);
            }
        }
    }
}

/// `render.match_lap`: each lap column under the body takes the body's colour from just above its seam.
fn match_lap(lap: &mut Rgba, body: &Rgba) {
    let vis = lap.visible();
    if vis.is_empty() {
        return;
    }
    for x in vis.x0..vis.x1 {
        let mut bott: Option<i32> = None;
        if x >= body.x && x < body.x1() {
            let lx = (x - body.x) as usize;
            for ly in (0..body.h).rev() {
                if body.at(lx, ly)[3] == 255 {
                    bott = Some(body.y + ly as i32);
                    break;
                }
            }
        }
        let Some(bott) = bott else { continue };
        let src = (bott - SS as i32).clamp(0, CH as i32 - 1);
        let sp = body.get(x, src);
        if sp[3] != 255 {
            continue;
        }
        let lx = (x - lap.x) as usize;
        for y in vis.y0..vis.y1 {
            if y > bott {
                let p = lap.at_mut(lx, (y - lap.y) as usize);
                if p[3] > 0 {
                    p[..3].copy_from_slice(&sp[..3]);
                }
            }
        }
    }
}

/// The rim's field for the union of `a` and `b` as placed this frame (13:14:3b, 13:14:3i): `take2.rim`'s band and
/// blurred-outline gradient over the outline's box and its margin.
fn rim_field(a: &Rgba, b: &Rgba) -> RimField {
    let r0 = a.visible().union(b.visible());
    if r0.is_empty() {
        return RimField {
            r: Rect {
                x0: 0,
                y0: 0,
                x1: 0,
                y1: 0,
            },
            band: vec![],
            gx: vec![],
            gy: vec![],
        };
    }
    let r = r0.grow(RIM_MARGIN).clip(canvas());
    let (w, h) = (r.w(), r.h());
    let mut al = vec![0f32; w * h];
    for ly in 0..h {
        for lx in 0..w {
            let (x, y) = (r.x0 + lx as i32, r.y0 + ly as i32);
            let m = a.get(x, y)[3].max(b.get(x, y)[3]);
            al[ly * w + lx] = m as f32 / 255.0;
        }
    }
    let inside: Vec<bool> = al.iter().map(|&v| v > 0.5).collect();
    let inner = cv::edt(&inside, w, h);
    let band: Vec<f32> = inner
        .iter()
        .map(|&d| {
            if d > 4.0 {
                (1.0 - (d - 5.0) / 9.0).clamp(0.0, 1.0)
            } else {
                0.0
            }
        })
        .collect();
    // the outline's direction is read only where the band is: the blur is worked out there and beside it
    let mut need = vec![false; w * h];
    for y in 0..h {
        for x in 0..w {
            if band[y * w + x] > 0.0 {
                need[y * w + x] = true;
                if x > 0 {
                    need[y * w + x - 1] = true;
                }
                if x + 1 < w {
                    need[y * w + x + 1] = true;
                }
                if y > 0 {
                    need[(y - 1) * w + x] = true;
                }
                if y + 1 < h {
                    need[(y + 1) * w + x] = true;
                }
            }
        }
    }
    let bl = cv::gaussian_blur_where(&al, w, h, 6.0, &need);
    let mut gx = vec![0f32; w * h];
    let mut gy = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if band[i] <= 0.0 {
                continue;
            }
            gx[i] = if w < 2 {
                0.0
            } else if x == 0 {
                bl[i + 1] - bl[i]
            } else if x == w - 1 {
                bl[i] - bl[i - 1]
            } else {
                (bl[i + 1] - bl[i - 1]) / 2.0
            };
            gy[i] = if h < 2 {
                0.0
            } else if y == 0 {
                bl[i + w] - bl[i]
            } else if y == h - 1 {
                bl[i] - bl[i - w]
            } else {
                (bl[i + w] - bl[i - w]) / 2.0
            };
        }
    }
    RimField { r, band, gx, gy }
}

/// The rim's tint of one pixel at canvas (`x`, `y`), the field read at (`qx`, `qy`).
#[inline]
fn tint(
    p: &mut [u8],
    f: &RimField,
    qx: f32,
    qy: f32,
    x: i32,
    y: i32,
    light: (f64, f64),
    color: [f64; 3],
    strength: f64,
) {
    let Some((band, gx, gy)) = f.at(qx, qy) else {
        return;
    };
    let (gx, gy) = (gx as f64, gy as f64);
    let dx = light.0 - x as f64;
    let dy = light.1 - y as f64;
    let n = dx.hypot(dy) + 1e-3;
    let gn = gx.hypot(gy) + 1e-6;
    let facing = (-(gx * dx + gy * dy) / (gn * n)).clamp(0.0, 1.0);
    let k = band as f64 * facing * strength;
    if k <= 0.0 {
        return;
    }
    for c in 0..3 {
        p[c] = ((p[c] as f64 * (1.0 - k) + color[c] * k) as f32) as u8;
    }
}

impl Figure {
    fn new(ch: Character, scene: &Scene) -> Result<Figure> {
        let s = ch.scale * SS as f64;
        let tx = ch.x_at[1] * SS as f64 - ch.x_at[0] * s;
        let field = Self::field(&ch, s, tx)?;
        let names: Vec<String> = ch.poses.keys().cloned().collect();
        let poses: Vec<(String, PosePrep)> = names
            .par_iter()
            .map(|name| {
                let p: &Pose = &ch.poses[name];
                let (m, b) = p.line;
                let ty = ch.band_to * SS as f64 - (m * ch.x_at[0] + b) * s;
                let mut lap = to_screen(&p.lap, s, tx, ty);
                tuck_lap(&mut lap);
                let front = to_screen(&p.front, s, tx, ty);
                let shadow = Self::shadow(&front, &scene.table);
                (
                    name.clone(),
                    PosePrep {
                        ty,
                        lap,
                        front,
                        shadow,
                    },
                )
            })
            .collect();
        Ok(Figure {
            ch,
            s,
            tx,
            field,
            poses: poses.into_iter().collect(),
        })
    }

    fn field(ch: &Character, s: f64, tx: f64) -> Result<Field> {
        let rest = ch
            .poses
            .get("rest")
            .ok_or_else(|| anyhow!("{} has no rest pose", ch.name))?;
        let m = rest.line.0;
        let wn = ch.size[0] as f64;
        let x0 = 0.max(tx as i64 - PAD) as i32;
        let x1 = (CW as i64).min((tx + wn * s) as i64 + PAD) as i32;
        let r = 1f64.hypot(m);
        let along = (1.0 / r, m / r);
        let away = (m / r, -1.0 / r);
        let fw = (x1 - x0).max(0) as usize;
        let mut g = vec![0f32; fw * CH];
        let mut b = vec![0f32; fw * CH];
        let (a0, a1) = (away.0 as f32, away.1 as f32);
        let (cx, cy) = (
            (ch.x_at[1] * SS as f64) as f32,
            (ch.band_to * SS as f64) as f32,
        );
        let sf = s as f32;
        let mut gmax = 0f32;
        let mut bmax = 0f32;
        for y in 0..CH {
            let ys = y as f32 - cy;
            for i in 0..fw {
                let xs = (x0 as usize + i) as f32 - cx;
                let h = ((a0 * xs + a1 * ys) / SS as f32).max(0.0);
                let gg = h - REACH * (h / REACH).tanh();
                let bb = CHEST * (gg / CHEST).tanh();
                let (gv, bv) = (gg * SS as f32 / sf, bb * SS as f32 / sf);
                g[y * fw + i] = gv;
                b[y * fw + i] = bv;
                gmax = gmax.max(gv);
                bmax = bmax.max(bv);
            }
        }
        Ok(Field {
            x0,
            x1,
            g,
            b,
            along,
            away,
            gmax,
            bmax,
        })
    }

    /// `take2.contact_shadow` of one front layer: the table's factor under it.
    fn shadow(front: &Rgba, table: &Rgba) -> Option<(Rect, Vec<f32>)> {
        let v = front.visible();
        if v.is_empty() {
            return None;
        }
        // shifted 10 px down and 4 left, then blurred (sigma 7: 28 px of reach)
        let r = Rect {
            x0: v.x0 - 4,
            y0: v.y0 + 10,
            x1: v.x1 - 4,
            y1: v.y1 + 10,
        }
        .grow(32)
        .clip(canvas());
        let (w, h) = (r.w(), r.h());
        let mut a = vec![0f32; w * h];
        for ly in 0..h {
            for lx in 0..w {
                let (x, y) = (r.x0 + lx as i32, r.y0 + ly as i32);
                a[ly * w + lx] = front.get(x + 4, y - 10)[3] as f32 / 255.0;
            }
        }
        let sh = cv::gaussian_blur(&a, w, h, 7.0);
        let mut f = vec![1f32; w * h];
        for ly in 0..h {
            for lx in 0..w {
                let (x, y) = (r.x0 + lx as i32, r.y0 + ly as i32);
                let ta = table.get(x, y)[3] as f32 / 255.0;
                f[ly * w + lx] = 1.0 - 0.32f32 * sh[ly * w + lx].clamp(0.0, 1.0) * ta;
            }
        }
        Some((r, f))
    }

    /// The box a face is drawn in (drawing px): the head, the eyes, the brows at any lift and every mouth.
    fn face_rect(&self) -> Rect {
        let ch = &self.ch;
        let mut r = ch.head.rect();
        for e in &ch.eyes {
            r = r.union(Rect {
                x0: e.bx[0],
                y0: e.bx[1],
                x1: e.bx[2],
                y1: e.bx[3],
            });
        }
        for (x, y, spr) in &ch.brows {
            r = r.union(Rect {
                x0: *x,
                y0: y - 24,
                x1: x + spr.w as i32,
                y1: y + spr.h as i32 + 24,
            });
        }
        for m in ch.mouths.values() {
            r = r.union(m.rect());
        }
        r
    }

    /// `take3.draw_face` on the head, in drawing px: pupils clipped to each eye, the lid, the brows, the mouth.
    fn face(&self, st: &CharState) -> Result<Rgba> {
        let ch = &self.ch;
        let r = self.face_rect();
        let mut hd = Rgba::new(r.x0, r.y0, r.w(), r.h());
        for ly in 0..ch.head.h {
            let a = ((ch.head.y - r.y0) as usize + ly) * hd.w + (ch.head.x - r.x0) as usize;
            hd.px[a * 4..(a + ch.head.w) * 4]
                .copy_from_slice(&ch.head.px[ly * ch.head.w * 4..(ly + 1) * ch.head.w * 4]);
        }
        for e in &ch.eyes {
            self.eye(&mut hd, e, st)?;
        }
        for (bx, by, spr) in &ch.brows {
            let oy = (*by as f64 - st.brow).round_ties_even() as i32;
            for ly in 0..spr.h {
                for lx in 0..spr.w {
                    let s = spr.at(lx, ly);
                    if s[3] == 0 {
                        continue;
                    }
                    let (x, y) = (bx + lx as i32, oy + ly as i32);
                    let (hx, hy) = ((x - hd.x) as usize, (y - hd.y) as usize);
                    cv::over(hd.at_mut(hx, hy), s);
                }
            }
        }
        let m = ch
            .mouths
            .get(&st.mouth)
            .ok_or_else(|| anyhow!("{} has no mouth {:?}", ch.name, st.mouth))?;
        for ly in 0..m.h {
            for lx in 0..m.w {
                let s = m.at(lx, ly);
                if s[3] != 0 {
                    let (x, y) = (m.x + lx as i32, m.y + ly as i32);
                    hd.at_mut((x - hd.x) as usize, (y - hd.y) as usize)
                        .copy_from_slice(s);
                }
            }
        }
        Ok(hd)
    }

    /// What one eye shows this frame: the pupil's and the highlight's boxes (eye px) and masks, and the lid.
    fn eye_draw<'a>(&'a self, e: &'a Eye, st: &CharState) -> Result<EyeDraw<'a>> {
        let ch = &self.ch;
        let [x0, y0, _, _] = e.bx;
        let px = e.center[0] - x0 as f64 + st.look[0];
        let py = e.center[1] - y0 as f64 + st.look[1];
        let r = e.r;
        let tr = |v: f64| v as i32; // Pillow truncates an ellipse's corners
        let pb = [tr(px - r), tr(py - r * 1.04), tr(px + r), tr(py + r * 1.04)];
        let hr = r * 0.3;
        let hb = [
            tr(px + r * 0.22 - hr),
            tr(py - r * 0.42 - hr),
            tr(px + r * 0.22 + hr),
            tr(py - r * 0.42 + hr),
        ];
        let ell = |b: [i32; 4]| {
            let k = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
            ch.ellipses
                .get(&k)
                .ok_or_else(|| anyhow!("{} has no {}x{} ellipse cell", ch.name, k.0, k.1))
        };
        let (pm, hm) = (ell(pb)?, ell(hb)?);
        let lid = if st.lid > 0.02 {
            e.lids
                .iter()
                .min_by(|a, b| (a.0 - st.lid).abs().total_cmp(&(b.0 - st.lid).abs()))
                .map(|l| &l.1)
        } else {
            None
        };
        Ok(EyeDraw {
            pb,
            hb,
            pm,
            hm,
            lid,
        })
    }

    fn eye(&self, hd: &mut Rgba, e: &Eye, st: &CharState) -> Result<()> {
        let [x0, y0, x1, y1] = e.bx;
        let (w, h) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let d = self.eye_draw(e, st)?;
        for ly in 0..h {
            for lx in 0..w {
                if let Some(c) = d.at(e, lx, ly) {
                    let (hx, hy) = (
                        (x0 + lx as i32 - hd.x) as usize,
                        (y0 + ly as i32 - hd.y) as usize,
                    );
                    hd.at_mut(hx, hy).copy_from_slice(&[c[0], c[1], c[2], 255]);
                }
            }
        }
        Ok(())
    }

    /// The head's turn about the chin and its dip (drawing px), as an affine matrix.
    fn turn(&self, st: &CharState) -> [f64; 6] {
        let ch = &self.ch;
        let mut m = cv::rotation(ch.nb_chin[0], ch.nb_chin[1], st.rot);
        m[5] += st.drop / ch.scale;
        m
    }

    /// The box (drawing px) a face whose visible box is `hr` is resampled into when turned by `m`.
    fn turn_box(&self, hr: Rect, m: [f64; 6]) -> Option<Rect> {
        if hr.is_empty() {
            return None;
        }
        let ch = &self.ch;
        let mut b = Rect::EMPTY;
        for (x, y) in [
            (hr.x0, hr.y0),
            (hr.x1, hr.y0),
            (hr.x0, hr.y1),
            (hr.x1, hr.y1),
        ] {
            let (x, y) = (x as f64, y as f64);
            let (u, v) = (m[0] * x + m[1] * y + m[2], m[3] * x + m[4] * y + m[5]);
            b = b.union(Rect {
                x0: u.floor() as i32,
                y0: v.floor() as i32,
                x1: u.ceil() as i32 + 1,
                y1: v.ceil() as i32 + 1,
            });
        }
        let lim = Rect {
            x0: 0,
            y0: 0,
            x1: ch.head_size[0] as i32,
            y1: ch.head_size[1] as i32,
        };
        Some(b.grow(2).clip(lim))
    }

    /// The face drawn for this frame, the head's turn about the chin with its dip, and the box (drawing px) the
    /// turned head is resampled into (`None` when the face is clear).
    fn head_turn(&self, st: &CharState) -> Result<(Rgba, [f64; 6], Option<Rect>)> {
        let hd = self.face(st)?;
        let m = self.turn(st);
        let b = self.turn_box(hd.visible(), m);
        Ok((hd, m, b))
    }

    fn frame<'a>(&'a self, st: &CharState, scene: &Scene) -> Result<FigFrame<'a>> {
        let ch = &self.ch;
        let pose = ch
            .poses
            .get(&st.pose)
            .ok_or_else(|| anyhow!("{} has no pose {:?}", ch.name, st.pose))?;
        let prep = &self.poses[&st.pose];
        let (hd, m, out) = self.head_turn(st)?;
        let hl = match out {
            Some(out) => cv::warp_affine(&hd, m, out),
            None => Rgba::default(),
        };
        let body = &pose.body;
        let hlr = hl.rect();
        let tap = |x: i32, y: i32| -> [u8; 4] {
            let mut d = body.get(x, y);
            if x >= hlr.x0 && x < hlr.x1 && y >= hlr.y0 && y < hlr.y1 {
                cv::over(&mut d, &hl.get(x, y));
            }
            d
        };
        let src = if hl.w > 0 {
            body.rect().union(hlr)
        } else {
            body.rect()
        };
        let mut placed = self.place(src, prep.ty, st, |sx, sy| cv::bilinear_by(tap, sx, sy));
        let over = pose
            .over
            .as_ref()
            .map(|o| self.place(o.rect(), prep.ty, st, |sx, sy| cv::bilinear(o, sx, sy)));
        let mut lap = prep.lap.clone();
        match_lap(&mut lap, &placed);
        // 13:14:3i: the rim's field from this frame's outline (body, head and front together), as `take2.rim`
        let rim = rim_field(&placed, &prep.front);
        let light = (scene.rim_from[0] * SS as f64, scene.rim_from[1] * SS as f64);
        let lit = |l: &mut Rgba, strength: f64| {
            let (x0, y0, w) = (l.x, l.y, l.w);
            if w == 0 {
                return;
            }
            l.px.par_chunks_mut(w * 4)
                .enumerate()
                .for_each(|(ly, row)| {
                    for lx in 0..w {
                        let px = &mut row[lx * 4..lx * 4 + 4];
                        if px[3] > 0 {
                            let (x, y) = (x0 + lx as i32, y0 + ly as i32);
                            tint(
                                px,
                                &rim,
                                x as f32,
                                y as f32,
                                x,
                                y,
                                light,
                                scene.rim_rgb,
                                strength,
                            );
                        }
                    }
                });
        };
        lit(&mut placed, BODY_RIM);
        let mut front = prep.front.clone();
        lit(&mut front, FRONT_RIM);
        // nothing of a clear pixel is kept
        if placed.w == 0 {
            placed = Rgba::default();
        }
        Ok(FigFrame {
            prep,
            body: placed,
            front,
            over,
            lap,
        })
    }

    /// The bend's factors for this frame: the lean along the table line and the breath away from it (`kax`, `kay`,
    /// `lnx`, `lny`, as `render.place` has them in float32).
    fn bend(&self, st: &CharState) -> [f32; 4] {
        let f = &self.field;
        let k = (st.lean * (std::f64::consts::PI / 180.0)).tan();
        let (ax, ay) = f.along;
        let (nx, ny) = f.away;
        [
            (k * ax) as f32,
            (k * ay) as f32,
            (st.lift * nx) as f32,
            (st.lift * ny) as f32,
        ]
    }

    /// The canvas box `place` draws a source box `src` (drawing px) into, before any pixel is sampled.
    fn place_rect(&self, src: Rect, ty: f64, st: &CharState) -> Rect {
        let f = &self.field;
        let [kax, kay, lnx, lny] = self.bend(st);
        let dx = (kax.abs() * f.gmax + lnx.abs() * f.bmax) as f64 + 2.0;
        let dy = (kay.abs() * f.gmax + lny.abs() * f.bmax) as f64 + 2.0;
        Rect {
            x0: (self.tx + self.s * (src.x0 as f64 - dx)).floor() as i32,
            y0: (ty + self.s * (src.y0 as f64 - dy)).floor() as i32,
            x1: (self.tx + self.s * (src.x1 as f64 + dx)).ceil() as i32 + 1,
            y1: (ty + self.s * (src.y1 as f64 + dy)).ceil() as i32 + 1,
        }
        .clip(Rect {
            x0: f.x0,
            y0: 0,
            x1: f.x1,
            y1: CH as i32,
        })
    }

    /// `render.place`: the canvas pixels of the figure's box, each read from the drawing at the point the bend
    /// moves it from (one bilinear resampling).
    fn place(
        &self,
        src: Rect,
        ty: f64,
        st: &CharState,
        sample: impl Fn(f32, f32) -> [u8; 4] + Sync,
    ) -> Rgba {
        let f = &self.field;
        let [kax, kay, lnx, lny] = self.bend(st);
        let (txf, tyf, sf) = (self.tx as f32, ty as f32, self.s as f32);
        let r = self.place_rect(src, ty, st);
        if r.is_empty() {
            return Rgba::default();
        }
        let mut out = Rgba::new(r.x0, r.y0, r.w(), r.h());
        let fw = (f.x1 - f.x0) as usize;
        let ow = out.w;
        out.px
            .par_chunks_mut(ow * 4)
            .enumerate()
            .for_each(|(ly, row)| {
                let y = r.y0 + ly as i32;
                let yv = (y as f32 - tyf) / sf;
                for lx in 0..ow {
                    let x = r.x0 + lx as i32;
                    let fi = y as usize * fw + (x - f.x0) as usize;
                    let (g, b) = (f.g[fi], f.b[fi]);
                    let mx = ((x as f32 - txf) / sf - kax * g) - lnx * b;
                    let my = (yv - kay * g) - lny * b;
                    let p = sample(mx, my);
                    if p[3] == 0 {
                        continue;
                    }
                    row[lx * 4..lx * 4 + 4].copy_from_slice(&p);
                }
            });
        out
    }
}
