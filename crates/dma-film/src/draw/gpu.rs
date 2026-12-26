//! Implements 13:14:1f, 13:14:2, 13:14:3b, 13:14:3i, 13:14:7e, 13:14:8b, 13:14:10j: `draw::Gpu`, the compositor on a
//! GPU through `wgpu` (Vulkan on an NVIDIA L4 or a software rasteriser, Metal on a Mac). It draws the same
//! `FrameState` as `draw::Cpu`, step for step (`gpu.wgsl`): the CPU still draws each face at drawing resolution
//! and works out every box a frame needs (the same code as `draw::Cpu`, so the boxes agree), and the GPU turns
//! the head, bends and places the figure and its over-head layer, works out the rim's field from this frame's
//! outline, lays the canvas down in `render.frame`'s order and reduces it with Pillow's Lanczos. The art is
//! uploaded once; a frame sends the two faces and a few hundred bytes of numbers and reads back the picture.
//! Several frames are in flight at once, each in its own set of buffers (a slot).

use super::{CH, CW, Cpu, Figure, FrameState, H, SEATS, W, canvas};
use crate::cv::{self, Rect, Rgba};
use anyhow::{Context, Result, anyhow, bail};
use bytemuck::{Pod, Zeroable};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::Instant;
use wgpu::util::DeviceExt;

const TAPS: usize = 16;
const PASSES: [&str; 13] = [
    "face",
    "warp",
    "place_body",
    "place_over",
    "alpha",
    "edt_col",
    "edt_row",
    "blur_h",
    "blur_v",
    "compose",
    "reduce_h",
    "reduce_v",
    "pack",
];

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct EyeP {
    bx: [i32; 4],
    hull: [i32; 4],
    pm: [i32; 4],
    hm: [i32; 4],
    pbhb: [i32; 4],
    off: [u32; 4],
    lid: [i32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct BrowP {
    r: [i32; 4],
    off: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct FigP {
    hd: [i32; 4],
    hl: [i32; 4],
    pl: [i32; 4],
    op: [i32; 4],
    body: [i32; 4],
    ovc: [i32; 4],
    lap: [i32; 4],
    front: [i32; 4],
    shadow: [i32; 4],
    rb: [i32; 4],
    lapv: [i32; 4],
    frontv: [i32; 4],
    field: [i32; 4],
    w0: [u32; 4],
    w1: [u32; 4],
    w2: [u32; 4],
    a0: [u32; 4],
    a1: [u32; 4],
    inv0: [f32; 4],
    inv1: [f32; 4],
    bend: [f32; 4],
    xf: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct FaceP {
    head: [i32; 4],
    mouth: [i32; 4],
    foff: [u32; 4],
    eye: [EyeP; 2],
    brow: [BrowP; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Default)]
struct Params {
    f: [FigP; 2],
    face: [FaceP; 2],
    comp: [i32; 4],
    red: [i32; 4],
    rows: [i32; 4],
    light: [f32; 4],
    rim: [f32; 4],
    s0: [u32; 4],
    s1: [u32; 4],
    s2: [u32; 4],
    g: [u32; 4],
}

fn r4(r: Rect) -> [i32; 4] {
    if r.is_empty() {
        [0; 4]
    } else {
        [r.x0, r.y0, r.x1, r.y1]
    }
}

/// Words appended to a buffer being built, and where each piece starts.
#[derive(Default)]
struct Words(Vec<u32>);

impl Words {
    fn rgba(&mut self, px: &[u8]) -> u32 {
        let o = self.0.len() as u32;
        self.0
            .extend(px.as_chunks::<4>().0.iter().map(|p| u32::from_le_bytes(*p)));
        o
    }

    fn rgb(&mut self, px: &[u8]) -> u32 {
        let o = self.0.len() as u32;
        self.0.extend(
            px.as_chunks::<3>()
                .0
                .iter()
                .map(|p| u32::from_le_bytes([p[0], p[1], p[2], 255])),
        );
        o
    }

    fn f32s(&mut self, v: &[f32]) -> u32 {
        let o = self.0.len() as u32;
        self.0.extend(v.iter().map(|f| f.to_bits()));
        o
    }

    fn mask(&mut self, m: &crate::atlas::Mask) -> (u32, Rect) {
        let o = self.0.len() as u32;
        self.0.extend(m.px.iter().map(|&v| v as u32));
        (
            o,
            Rect {
                x0: m.x,
                y0: m.y,
                x1: m.x + m.w as i32,
                y1: m.y + m.h as i32,
            },
        )
    }

    fn u32s(&mut self, v: impl IntoIterator<Item = u32>) -> u32 {
        let o = self.0.len() as u32;
        self.0.extend(v);
        o
    }
}

/// One pose's layers in a figure's art buffer.
struct PoseArt {
    body: (u32, Rect),
    over: Option<(u32, Rect)>,
    lap: (u32, Rect),
    front: (u32, Rect),
    shadow: Option<(u32, Rect)>,
    lapv: Rect,
    frontv: Rect,
}

/// One eye's cells: its clip and its lids (in the atlas's order, with their widths).
struct EyeArt {
    hull: (u32, Rect),
    lids: Vec<(u32, i32)>,
}

struct FigArt {
    poses: HashMap<String, PoseArt>,
    g: u32,
    b: u32,
    face: Rect,
    head: (u32, Rect),
    head_vis: Rect,
    mouths: HashMap<String, (u32, Rect, Rect)>,
    eyes: Vec<EyeArt>,
    ellipses: HashMap<(usize, usize), (u32, Rect)>,
    /// each brow: its cell and the box of its visible pixels, in the cell's own px
    brows: Vec<(u32, Rect)>,
    /// offsets in a slot's work buffer: face, head, placed, over, alpha, columns, band, blur, blurred, atomics
    w: [u32; 10],
    /// the widest canvas columns the rim's box can take
    rim_x: (i32, i32),
}

impl FigArt {
    fn new(fig: &Figure, words: &mut Words) -> Result<FigArt> {
        let ch = &fig.ch;
        if ch.eyes.len() > 2 || ch.brows.len() > 2 {
            bail!(
                "{} has {} eyes and {} brows; draw::Gpu draws at most two of each",
                ch.name,
                ch.eyes.len(),
                ch.brows.len()
            );
        }
        let head = (words.rgba(&ch.head.px), ch.head.rect());
        let mouths = ch
            .mouths
            .iter()
            .map(|(k, m)| (k.clone(), (words.rgba(&m.px), m.rect(), m.visible())))
            .collect();
        let eyes = ch
            .eyes
            .iter()
            .map(|e| EyeArt {
                hull: words.mask(&e.hull),
                lids: e
                    .lids
                    .iter()
                    .map(|(_, l)| (words.rgba(&l.px), l.w as i32))
                    .collect(),
            })
            .collect();
        let ellipses = ch
            .ellipses
            .iter()
            .map(|(k, m)| (*k, words.mask(m)))
            .collect();
        let brows = ch
            .brows
            .iter()
            .map(|(_, _, spr)| {
                let mut v = spr.visible();
                // in the sprite's own px
                v = Rect {
                    x0: v.x0 - spr.x,
                    y0: v.y0 - spr.y,
                    x1: v.x1 - spr.x,
                    y1: v.y1 - spr.y,
                };
                (words.rgba(&spr.px), v)
            })
            .collect();
        let g = words.f32s(&fig.field.g);
        let b = words.f32s(&fig.field.b);
        let mut poses = HashMap::new();
        let (mut rx0, mut rx1) = (fig.field.x0, fig.field.x1);
        for (name, p) in &ch.poses {
            let prep = &fig.poses[name];
            let cell = |w: &mut Words, c: &Rgba| (w.rgba(&c.px), c.rect());
            let body = cell(words, &p.body);
            let over = p.over.as_ref().map(|o| cell(words, o));
            let lap = cell(words, &prep.lap);
            let front = cell(words, &prep.front);
            let shadow = prep.shadow.as_ref().map(|(r, v)| (words.f32s(v), *r));
            let frontv = prep.front.visible();
            if !frontv.is_empty() {
                rx0 = rx0.min(frontv.x0);
                rx1 = rx1.max(frontv.x1);
            }
            poses.insert(
                name.clone(),
                PoseArt {
                    body,
                    over,
                    lap,
                    front,
                    shadow,
                    lapv: prep.lap.visible(),
                    frontv,
                },
            );
        }
        Ok(FigArt {
            poses,
            g,
            b,
            face: fig.face_rect(),
            head,
            head_vis: ch.head.visible(),
            mouths,
            eyes,
            ellipses,
            brows,
            w: [0; 10],
            rim_x: (
                (rx0 - super::RIM_MARGIN).max(0),
                (rx1 + super::RIM_MARGIN).min(CW as i32),
            ),
        })
    }

    /// This frame's face for the GPU, and the box of its visible pixels (what `face(st).visible()` is on the CPU,
    /// without drawing it): the head's, the eyes' drawn pixels, the lifted brows' and the mouth's.
    fn face(&self, fig: &Figure, st: &super::CharState, p: &mut FaceP) -> Result<Rect> {
        let ch = &fig.ch;
        let mut vis = self.head_vis;
        let (moff, mr, mv) = self
            .mouths
            .get(&st.mouth)
            .ok_or_else(|| anyhow!("{} has no mouth {:?}", ch.name, st.mouth))?;
        for (k, (e, ea)) in ch.eyes.iter().zip(&self.eyes).enumerate() {
            let d = fig.eye_draw(e, st)?;
            let [x0, y0, x1, y1] = e.bx;
            for ly in 0..(y1 - y0).max(0) as usize {
                for lx in 0..(x1 - x0).max(0) as usize {
                    if d.at(e, lx, ly).is_some() {
                        let (x, y) = (x0 + lx as i32, y0 + ly as i32);
                        vis = vis.union(Rect {
                            x0: x,
                            y0: y,
                            x1: x + 1,
                            y1: y + 1,
                        });
                    }
                }
            }
            // the masks are keyed by the box they fill, as `draw::Cpu` looks them up
            let ell = |b: [i32; 4]| {
                let k = ((b[2] - b[0]) as usize, (b[3] - b[1]) as usize);
                self.ellipses
                    .get(&k)
                    .copied()
                    .ok_or_else(|| anyhow!("{} has no {}x{} ellipse cell", ch.name, k.0, k.1))
            };
            let (pmo, pmr) = ell(d.pb)?;
            let (hmo, hmr) = ell(d.hb)?;
            let lid = d.lid.and_then(|l| {
                e.lids
                    .iter()
                    .position(|(_, c)| std::ptr::eq(c, l))
                    .map(|i| ea.lids[i])
            });
            p.eye[k] = EyeP {
                bx: e.bx,
                hull: r4(ea.hull.1),
                pm: [pmr.x0, pmr.y0, pmr.x1, pmr.y1],
                hm: [hmr.x0, hmr.y0, hmr.x1, hmr.y1],
                pbhb: [d.pb[0], d.pb[1], d.hb[0], d.hb[1]],
                off: [ea.hull.0, pmo, hmo, lid.map_or(0, |l| l.0)],
                lid: [lid.is_some() as i32, lid.map_or(0, |l| l.1), 0, 0],
            };
        }
        for (k, ((bx, by, spr), (off, v))) in ch.brows.iter().zip(&self.brows).enumerate() {
            let oy = (*by as f64 - st.brow).round_ties_even() as i32;
            p.brow[k] = BrowP {
                r: [*bx, oy, bx + spr.w as i32, oy + spr.h as i32],
                off: [*off, 1, 0, 0],
            };
            if !v.is_empty() {
                vis = vis.union(Rect {
                    x0: bx + v.x0,
                    y0: oy + v.y0,
                    x1: bx + v.x1,
                    y1: oy + v.y1,
                });
            }
        }
        vis = vis.union(*mv);
        p.head = r4(self.head.1);
        p.mouth = r4(*mr);
        p.foff = [self.head.0, *moff, 0, 0];
        Ok(vis)
    }
}

struct Slot {
    params: wgpu::Buffer,
    work: wgpu::Buffer,
    atom: wgpu::Buffer,
    read: wgpu::Buffer,
    bind: wgpu::BindGroup,
}

/// What the CPU works out for one frame before the GPU draws it.
struct Prep {
    p: Params,
    /// per seat: the lap's, the front's and the shadow's boxes (the parts of 13:14:8b's box that never move)
    fixed: [Rect; 2],
}

const READ_RGB: u64 = (W * H * 3) as u64;
const ATOMS: usize = 8 + CW;

/// Everything of a `Gpu` but its `draw::Cpu`.
struct Parts {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipes: Vec<wgpu::ComputePipeline>,
    arts: [FigArt; 2],
    scene_off: [u32; 12],
    kern_n: usize,
    g: [u32; 4],
    slots: Mutex<Vec<Slot>>,
    adapter: String,
}

impl Parts {
    fn with(self, cpu: Cpu) -> Gpu {
        Gpu {
            cpu,
            device: self.device,
            queue: self.queue,
            pipes: self.pipes,
            arts: self.arts,
            scene_off: self.scene_off,
            kern_n: self.kern_n,
            g: self.g,
            slots: self.slots,
            times: Mutex::new([0.0; 4]),
            adapter: self.adapter,
        }
    }
}

pub struct Gpu {
    cpu: Cpu,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipes: Vec<wgpu::ComputePipeline>,
    arts: [FigArt; 2],
    scene_off: [u32; 12],
    kern_n: usize,
    g: [u32; 4],
    slots: Mutex<Vec<Slot>>,
    times: Mutex<[f64; 4]>,
    /// The adapter drawing: its name, backend and kind (13:14:10j).
    pub adapter: String,
}

/// The adapter `DMA_FILM_GPU` asks for: the fastest by default, or with `software` the fallback adapter (a
/// software rasteriser such as Mesa's lavapipe, 13:14:10j).
fn device() -> Result<(wgpu::Device, wgpu::Queue, String)> {
    let software = std::env::var("DMA_FILM_GPU").is_ok_and(|v| v == "software");
    let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
        backends: wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY),
        ..Default::default()
    });
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
        power_preference: wgpu::PowerPreference::HighPerformance,
        force_fallback_adapter: software,
        compatible_surface: None,
    }))
    .ok_or_else(|| {
        anyhow!(
            "no {}GPU adapter (wgpu found none{})",
            if software { "software " } else { "" },
            if cfg!(target_os = "linux") {
                "; is the Vulkan loader and a driver, or Mesa's lavapipe, installed?"
            } else {
                ""
            }
        )
    })?;
    let info = adapter.get_info();
    let have = adapter.limits();
    let limits = wgpu::Limits {
        max_storage_buffer_binding_size: have.max_storage_buffer_binding_size,
        max_buffer_size: have.max_buffer_size,
        max_storage_buffers_per_shader_stage: have.max_storage_buffers_per_shader_stage.max(5),
        max_compute_workgroups_per_dimension: have.max_compute_workgroups_per_dimension,
        ..wgpu::Limits::downlevel_defaults()
    };
    let (device, queue) = pollster::block_on(adapter.request_device(
        &wgpu::DeviceDescriptor {
            label: Some("dma-film"),
            required_features: wgpu::Features::empty(),
            required_limits: limits,
            memory_hints: wgpu::MemoryHints::Performance,
        },
        None,
    ))
    .context("the GPU refused a device")?;
    let name = format!(
        "{} ({:?}, {:?}, {})",
        info.name, info.backend, info.device_type, info.driver_info
    );
    Ok((device, queue, name))
}

impl Gpu {
    /// The renderer for one date on the GPU; `slots` frames are in flight at once, in two groups (each slot holds
    /// about 150 MB of working buffers).
    /// On failure the `draw::Cpu` is handed back, so a date can still be drawn (13:14:7e).
    #[allow(clippy::result_large_err)] // made once a process; the CPU comes back to draw with when it fails
    pub fn new(cpu: Cpu, slots: usize) -> std::result::Result<Gpu, (Cpu, anyhow::Error)> {
        match Self::build(&cpu, slots) {
            Ok(parts) => Ok(parts.with(cpu)),
            Err(e) => Err((cpu, e)),
        }
    }

    /// Frames in flight at once.
    pub fn slots(&self) -> usize {
        self.slots.lock().map_or(1, |s| s.len())
    }

    fn build(cpu: &Cpu, slots: usize) -> Result<Parts> {
        let (device, queue, adapter) = device()?;
        let sc = &cpu.scene;
        // the scene's buffer: plate, base canvas, its reduction, table, candle, shade, the taps, the kernel
        let mut s = Words::default();
        let bg = s.rgb(&sc.bg);
        let base = s.rgb(&cpu.base);
        let small = s.rgb(&cpu.small);
        let table = s.rgba(&sc.table.px);
        let candle = s.rgba(&sc.candle.px);
        let under = s.f32s(&sc.under_k);
        let taps = |s: &mut Words, t: &cv::Taps| -> Result<(u32, u32)> {
            if t.weights.iter().any(|w| w.len() > TAPS) {
                bail!("a Lanczos sample has more than {TAPS} taps");
            }
            let first = s.u32s(
                t.first
                    .iter()
                    .zip(&t.weights)
                    .map(|(&f, w)| f as u32 | (w.len() as u32) << 16),
            );
            let wts = s.u32s(
                t.weights
                    .iter()
                    .flat_map(|w| (0..TAPS).map(move |j| w.get(j).copied().unwrap_or(0) as u32)),
            );
            Ok((first, wts))
        };
        let (txf, txw) = taps(&mut s, &cpu.tx)?;
        let (tyf, tyw) = taps(&mut s, &cpu.ty)?;
        let kern = cv::gaussian_kernel(6.0);
        let kk = s.f32s(&kern);
        let lut: Vec<f32> = (0..256).map(|m| m as f32 / 255.0).collect();
        let lu = s.f32s(&lut);
        let scene_off = [
            bg, base, small, table, candle, under, txf, txw, tyf, tyw, kk, lu,
        ];
        let mut aw = [Words::default(), Words::default()];
        let mut arts = [
            FigArt::new(&cpu.figs[0], &mut aw[0])?,
            FigArt::new(&cpu.figs[1], &mut aw[1])?,
        ];
        // a slot's work buffer: per seat its face, head, placed body and over layer, the rim's planes; then the
        // canvas, the horizontal pass, the output and the packed RGB
        let mut n = 0u32;
        let mut take = |k: usize| {
            let o = n;
            n += k.div_ceil(64) as u32 * 64;
            o
        };
        for (fa, fig) in arts.iter_mut().zip(&cpu.figs) {
            let fw = (fig.field.x1 - fig.field.x0).max(0) as usize;
            let rim = (fa.rim_x.1 - fa.rim_x.0).max(0) as usize * CH;
            let head = fig.ch.head_size[0] * fig.ch.head_size[1];
            let mut w = [0u32; 10];
            w[0] = take(fa.face.w() * fa.face.h());
            w[1] = take(head);
            w[2] = take(fw * CH);
            w[3] = take(fw * CH);
            for k in 4..9 {
                w[k] = take(rim);
            }
            fa.w = w;
        }
        let g = [
            take(CW * CH),
            take(W * CH),
            take(W * H),
            take(W * H * 3 / 4),
        ];
        let words = n as u64;
        arts[0].w[9] = 0;
        arts[1].w[9] = ATOMS as u32;
        let lim = device.limits().max_storage_buffer_binding_size as u64;
        for (what, len) in [
            ("scene", s.0.len() as u64 * 4),
            ("left atlas", aw[0].0.len() as u64 * 4),
            ("right atlas", aw[1].0.len() as u64 * 4),
            ("work", words * 4),
        ] {
            if len > lim {
                bail!(
                    "the {what} buffer is {} MB; this GPU binds at most {} MB",
                    len >> 20,
                    lim >> 20
                );
            }
        }
        let init = |label: &str, w: &[u32]| {
            device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some(label),
                contents: bytemuck::cast_slice(w),
                usage: wgpu::BufferUsages::STORAGE,
            })
        };
        let scene_buf = init("scene", &s.0);
        let art_bufs = [init("left", &aw[0].0), init("right", &aw[1].0)];
        drop(aw);
        // a shader or pipeline this device refuses is an error (and the date drawn on the CPU), not a panic
        device.push_error_scope(wgpu::ErrorFilter::Validation);
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("draw::Gpu"),
            source: wgpu::ShaderSource::Wgsl(include_str!("gpu.wgsl").into()),
        });
        let entry = |b: u32, ty: wgpu::BindingType| wgpu::BindGroupLayoutEntry {
            binding: b,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty,
            count: None,
        };
        let storage = |read_only| wgpu::BindingType::Buffer {
            ty: wgpu::BufferBindingType::Storage { read_only },
            has_dynamic_offset: false,
            min_binding_size: None,
        };
        let bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("draw::Gpu"),
            entries: &[
                entry(
                    0,
                    wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                ),
                entry(1, storage(true)),
                entry(2, storage(true)),
                entry(3, storage(true)),
                entry(4, storage(false)),
                entry(5, storage(false)),
            ],
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("draw::Gpu"),
            bind_group_layouts: &[&bgl],
            push_constant_ranges: &[],
        });
        let pipes = PASSES
            .iter()
            .map(|e| {
                device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                    label: Some(e),
                    layout: Some(&pl),
                    module: &module,
                    entry_point: Some(e),
                    compilation_options: Default::default(),
                    cache: None,
                })
            })
            .collect();
        if let Some(e) = pollster::block_on(device.pop_error_scope()) {
            bail!("the GPU refused draw::Gpu's shader: {e}");
        }
        let mk = |label: &str, size: u64, usage: wgpu::BufferUsages| {
            device.create_buffer(&wgpu::BufferDescriptor {
                label: Some(label),
                size,
                usage,
                mapped_at_creation: false,
            })
        };
        use wgpu::BufferUsages as U;
        let slots = (0..slots.max(1))
            .map(|_| {
                let params = mk(
                    "params",
                    std::mem::size_of::<Params>() as u64,
                    U::UNIFORM | U::COPY_DST,
                );
                let work = mk("work", words * 4, U::STORAGE | U::COPY_DST | U::COPY_SRC);
                let atom = mk(
                    "atoms",
                    (2 * ATOMS * 4) as u64,
                    U::STORAGE | U::COPY_DST | U::COPY_SRC,
                );
                let read = mk("read", READ_RGB + 64, U::MAP_READ | U::COPY_DST);
                let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("slot"),
                    layout: &bgl,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: params.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: scene_buf.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: art_bufs[0].as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: art_bufs[1].as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: work.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 5,
                            resource: atom.as_entire_binding(),
                        },
                    ],
                });
                Slot {
                    params,
                    work,
                    atom,
                    read,
                    bind,
                }
            })
            .collect();
        Ok(Parts {
            device,
            queue,
            pipes,
            arts,
            scene_off,
            kern_n: kern.len(),
            g,
            slots: Mutex::new(slots),
            adapter,
        })
    }

    /// The `draw::Cpu` whose art this renderer was made from.
    pub fn cpu(&self) -> &Cpu {
        &self.cpu
    }

    /// What the CPU works out for a frame: the faces, the head's turn, every box (as `draw::Cpu::draw`).
    fn prep(&self, st: &FrameState) -> Result<Prep> {
        let mut p = Params::default();
        let mut fixed = [Rect::EMPTY; 2];
        let mut comp = Rect::EMPTY;
        for (k, (fig, seat)) in self.cpu.figs.iter().zip(SEATS).enumerate() {
            let cs = st
                .chars
                .get(seat)
                .ok_or_else(|| anyhow!("the frame has no state for seat {seat}"))?;
            let ch = &fig.ch;
            let pa = self.arts[k]
                .poses
                .get(&cs.pose)
                .ok_or_else(|| anyhow!("{} has no pose {:?}", ch.name, cs.pose))?;
            let pose = &ch.poses[&cs.pose];
            let prep = &fig.poses[&cs.pose];
            let m = fig.turn(cs);
            let vis = self.arts[k].face(fig, cs, &mut p.face[k])?;
            let hl = fig.turn_box(vis, m).unwrap_or(Rect::EMPTY);
            let src = pose.body.rect().union(hl);
            let pl = fig.place_rect(src, prep.ty, cs);
            let op = pose
                .over
                .as_ref()
                .map_or(Rect::EMPTY, |o| fig.place_rect(o.rect(), prep.ty, cs));
            let rb = pl.union(pa.frontv).grow(super::RIM_MARGIN).clip(canvas());
            let sh = pa.shadow.map_or(Rect::EMPTY, |s| s.1);
            fixed[k] = pa.lapv.union(pa.frontv).union(sh);
            comp = comp.union(pl).union(op).union(fixed[k]);
            let inv = cv::invert_affine(m);
            let fa = &self.arts[k];
            let [kax, kay, lnx, lny] = fig.bend(cs);
            p.f[k] = FigP {
                hd: r4(fa.face),
                hl: r4(hl),
                pl: r4(pl),
                op: r4(op),
                body: r4(pa.body.1),
                ovc: r4(pa.over.map_or(Rect::EMPTY, |o| o.1)),
                lap: r4(pa.lap.1),
                front: r4(pa.front.1),
                shadow: r4(sh),
                rb: r4(rb),
                lapv: r4(pa.lapv),
                frontv: r4(pa.frontv),
                field: [fig.field.x0, fig.field.x1, fig.field.x1 - fig.field.x0, 0],
                w0: [fa.w[0], fa.w[1], fa.w[2], fa.w[3]],
                w1: [fa.w[4], fa.w[5], fa.w[6], fa.w[7]],
                w2: [fa.w[8], fa.w[9], 0, 0],
                a0: [pa.body.0, pa.over.map_or(0, |o| o.0), pa.lap.0, pa.front.0],
                a1: [pa.shadow.map_or(0, |s| s.0), fa.g, fa.b, 0],
                inv0: [inv[0] as f32, inv[1] as f32, inv[2] as f32, 0.0],
                inv1: [inv[3] as f32, inv[4] as f32, inv[5] as f32, 0.0],
                bend: [kax, kay, lnx, lny],
                xf: [
                    fig.tx as f32,
                    prep.ty as f32,
                    fig.s as f32,
                    1.0 / fig.s as f32,
                ],
            };
        }
        let comp = comp.grow(8).clip(canvas());
        p.comp = r4(comp);
        if !comp.is_empty() {
            let (ox0, ox1) = self.cpu.tx.touching(comp.x0 as usize, comp.x1 as usize);
            let (oy0, oy1) = self.cpu.ty.touching(comp.y0 as usize, comp.y1 as usize);
            let ty = &self.cpu.ty;
            let r0 = ty.first[oy0];
            let r1 = (oy0..oy1)
                .map(|y| ty.first[y] + ty.weights[y].len())
                .max()
                .unwrap_or(r0);
            p.red = [ox0 as i32, oy0 as i32, ox1 as i32, oy1 as i32];
            p.rows = [r0 as i32, r1 as i32, self.kern_n as i32, 0];
        } else {
            p.rows = [0, 0, self.kern_n as i32, 0];
        }
        let sc = &self.cpu.scene;
        p.light = [
            (sc.rim_from[0] * super::SS as f64) as f32,
            (sc.rim_from[1] * super::SS as f64) as f32,
            0.0,
            0.0,
        ];
        p.rim = [
            sc.rim_rgb[0] as f32,
            sc.rim_rgb[1] as f32,
            sc.rim_rgb[2] as f32,
            0.0,
        ];
        let o = &self.scene_off;
        p.s0 = [o[0], o[1], o[2], o[3]];
        p.s1 = [o[4], o[5], o[6], o[7]];
        p.s2 = [o[8], o[9], o[10], o[11]];
        p.g = self.g;
        Ok(Prep { p, fixed })
    }

    /// Records and submits one frame's passes into `slot`, and asks for its picture to be read back.
    fn submit(&self, slot: &Slot, pr: &Prep) -> wgpu::SubmissionIndex {
        let q = &self.queue;
        q.write_buffer(&slot.params, 0, bytemuck::bytes_of(&pr.p));
        let mut enc = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor { label: None });
        enc.clear_buffer(&slot.atom, 0, None);
        let wg = |r: [i32; 4]| -> (u32, u32) {
            (
                ((r[2] - r[0]).max(0) as u32).div_ceil(16),
                ((r[3] - r[1]).max(0) as u32).div_ceil(16),
            )
        };
        let most = |a: [i32; 4], b: [i32; 4]| {
            let (x0, y0) = wg(a);
            let (x1, y1) = wg(b);
            (x0.max(x1), y0.max(y1))
        };
        let f = &pr.p.f;
        let plan: [(u32, u32, u32); 13] = {
            let hd = most(f[0].hd, f[1].hd);
            let hl = most(f[0].hl, f[1].hl);
            let pl = most(f[0].pl, f[1].pl);
            let op = most(f[0].op, f[1].op);
            let rb = most(f[0].rb, f[1].rb);
            let rbw = f
                .iter()
                .map(|g| (g.rb[2] - g.rb[0]).max(0) as u32)
                .max()
                .unwrap_or(0);
            let comp = wg(pr.p.comp);
            let red = wg([pr.p.red[0], pr.p.rows[0], pr.p.red[2], pr.p.rows[1]]);
            [
                (hd.0, hd.1, 2),
                (hl.0, hl.1, 2),
                (pl.0, pl.1, 2),
                (op.0, op.1, 2),
                (rb.0, rb.1, 2),
                (rbw.div_ceil(64), 1, 2),
                (rb.0, rb.1, 2),
                (rb.0, rb.1, 2),
                (rb.0, rb.1, 2),
                (comp.0, comp.1, 1),
                (red.0, red.1, 1),
                ((W as u32).div_ceil(16), (H as u32).div_ceil(16), 1),
                (((W * H / 4) as u32).div_ceil(256), 1, 1),
            ]
        };
        {
            let mut pass = enc.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("frame"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &slot.bind, &[]);
            for (pipe, &(x, y, z)) in self.pipes.iter().zip(&plan) {
                if x == 0 || y == 0 {
                    continue;
                }
                pass.set_pipeline(pipe);
                pass.dispatch_workgroups(x, y, z);
            }
        }
        enc.copy_buffer_to_buffer(&slot.work, self.g[3] as u64 * 4, &slot.read, 0, READ_RGB);
        enc.copy_buffer_to_buffer(&slot.atom, 0, &slot.read, READ_RGB, 32);
        enc.copy_buffer_to_buffer(
            &slot.atom,
            (ATOMS * 4) as u64,
            &slot.read,
            READ_RGB + 32,
            32,
        );
        let i = q.submit(Some(enc.finish()));
        slot.read
            .slice(..)
            .map_async(wgpu::MapMode::Read, |r| r.expect("reading a frame back"));
        i
    }

    /// The picture read back from `slot`, with the boxes drawn (as `draw::Cpu::draw`) and the caption.
    fn collect(&self, slot: &Slot, pr: &Prep, st: &FrameState) -> (Vec<u8>, Vec<[usize; 4]>) {
        let (mut out, atoms) = {
            let v = slot.read.slice(..).get_mapped_range();
            let out = v[..READ_RGB as usize].to_vec();
            let a: Vec<i32> = v[READ_RGB as usize..READ_RGB as usize + 64]
                .as_chunks::<4>()
                .0
                .iter()
                .map(|b| i32::from_le_bytes(*b))
                .collect();
            (out, a)
        };
        slot.read.unmap();
        let seen = |a: &[i32]| {
            if a[2] == 0 {
                Rect::EMPTY
            } else {
                Rect {
                    x0: 65536 - a[0],
                    y0: 65536 - a[1],
                    x1: a[2],
                    y1: a[3],
                }
            }
        };
        let mut r = Rect::EMPTY;
        for k in 0..2 {
            let a = &atoms[k * 8..k * 8 + 8];
            r = r
                .union(seen(&a[..4]))
                .union(seen(&a[4..]))
                .union(pr.fixed[k]);
        }
        let mut boxes = Vec::new();
        if !r.is_empty() {
            let (ox0, ox1) = self
                .cpu
                .tx
                .touching(r.x0.max(0) as usize, r.x1.min(CW as i32) as usize);
            let (oy0, oy1) = self
                .cpu
                .ty
                .touching(r.y0.max(0) as usize, r.y1.min(CH as i32) as usize);
            boxes.push([ox0, oy0, ox1, oy1]);
        }
        if let (Some(cap), Some(c)) = (&self.cpu.captioner, &st.caption) {
            boxes.push(cap.draw(&mut out, W, H, &c.name, &c.lines));
        }
        (out, boxes)
    }

    /// The pictures of `states` in order, each with the boxes drawn for it. The slots are two groups: while the GPU
    /// draws one group's frames the CPU reads back the other's and works out the next frames' faces and boxes.
    pub fn draw_many(&self, states: &[FrameState]) -> Result<Vec<super::Drawn>> {
        let slots = self
            .slots
            .lock()
            .map_err(|_| anyhow!("a GPU slot panicked"))?;
        let half = (slots.len() / 2).max(1);
        let groups: Vec<&[Slot]> = slots.chunks(half).take(2).collect();
        let mut out = Vec::with_capacity(states.len());
        let mut pending = std::collections::VecDeque::new();
        let mut chunks = states.chunks(half).enumerate().peekable();
        while chunks.peek().is_some() || !pending.is_empty() {
            if pending.len() < groups.len()
                && let Some((k, c)) = chunks.next()
            {
                let t = Instant::now();
                let preps: Vec<Prep> = c.par_iter().map(|s| self.prep(s)).collect::<Result<_>>()?;
                let t1 = Instant::now();
                let group = groups[k % groups.len()];
                let mut last = None;
                for (slot, pr) in group.iter().zip(&preps) {
                    last = Some(self.submit(slot, pr));
                }
                self.time(0, t1 - t);
                self.time(1, t1.elapsed());
                pending.push_back((c, preps, group, last));
                if pending.len() < groups.len() && chunks.peek().is_some() {
                    continue;
                }
            }
            let Some((c, preps, group, last)) = pending.pop_front() else {
                break;
            };
            let t = Instant::now();
            if let Some(i) = last {
                self.device
                    .poll(wgpu::Maintain::WaitForSubmissionIndex(i))
                    .panic_on_timeout();
            }
            let t1 = Instant::now();
            self.time(2, t1 - t);
            out.extend(
                group
                    .par_iter()
                    .zip(&preps)
                    .zip(c)
                    .map(|((slot, pr), st)| self.collect(slot, pr, st))
                    .collect::<Vec<_>>(),
            );
            self.time(3, t1.elapsed());
        }
        Ok(out)
    }

    fn time(&self, k: usize, d: std::time::Duration) {
        if let Ok(mut t) = self.times.lock() {
            t[k] += d.as_secs_f64();
        }
    }

    /// Seconds spent so far working out frames (faces and boxes), recording and submitting them, waiting for the
    /// GPU, and reading them back with their captions (13:14:10j's measurements).
    pub fn times(&self) -> [f64; 4] {
        self.times.lock().map_or([0.0; 4], |t| *t)
    }

    /// One frame's picture and boxes.
    pub fn draw(&self, st: &FrameState) -> Result<(Vec<u8>, Vec<[usize; 4]>)> {
        Ok(self.draw_many(std::slice::from_ref(st))?.remove(0))
    }
}
