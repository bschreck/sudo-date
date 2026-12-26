//! Implements 13:3:1d, 13:3:1e, 13:3:1f, 13:14:10q: `dma_studio.kit.measure` in Rust, step for step: the kit's
//! measured `kit.json` from its drawings, or the rejection (with the Python's reason word for word) of drawings
//! that cannot make a working kit. Coordinates are in the base drawing's own pixels (`rest.png`).

use super::contour::{Pt, approx_poly_dp, area, convex_hull, fill_convex, find_external};
use super::morph::{
    Mask, argmax, bincount, closing, dilate, erode, fill_holes, label, opening, select,
};
use super::phase::{Rgb, load_rgb, shift_between, translate};
use crate::cv::edt;
use anyhow::{Result, anyhow};
use serde_json::{Value, json};
use std::path::Path;

pub const POSES: [&str; 6] = ["rest", "raise", "hold", "sip", "mid", "mid_sip"];
pub const REQUIRED: [&str; 2] = ["rest", "hold"];
const HAIR_W: f64 = 0.45;
const ONE_SHAPE: f64 = 0.35;
const OUTLINE_REACH: f64 = 0.02;
const BELOW_MOUTH: f64 = 0.025;

/// The drawings cannot make a working kit; the job is rejected with this reason.
#[derive(Debug, Clone, PartialEq)]
pub struct Rejected(pub String);

impl std::fmt::Display for Rejected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Rejected {}

fn reject<T>(why: impl Into<String>) -> Result<T> {
    Err(anyhow::Error::new(Rejected(why.into())))
}

/// Python's `round` (half to even) to an integer.
fn py_round(v: f64) -> i64 {
    v.round_ties_even() as i64
}

/// Python's `f"{v:.0%}"`.
fn pct(v: f64) -> String {
    format!("{}%", (v * 100.0).round_ties_even() as i64)
}

type Box4 = [i64; 4];

/// `take2._alpha`: (the character, the green table band) of a drawing.
pub fn alpha(img: &Rgb) -> (Mask, Mask) {
    let (w, h) = (img.w, img.h);
    let c0 = img.at(6, 6);
    let mut green = Mask::new(w, h);
    let mut bg = Mask::new(w, h);
    for y in 0..h {
        for x in 0..w {
            let [r, g, b] = img.at(x, y);
            let (r, g, b) = (r as i32, g as i32, b as i32);
            let gr = (g > 150 && r < 120 && b < 120)
                || (g > 90 && r < 70 && b < 70 && g as f64 > r as f64 * 1.8);
            green.set(x, y, gr);
            let d = (r - c0[0] as i32).abs() + (g - c0[1] as i32).abs() + (b - c0[2] as i32).abs();
            bg.set(x, y, d < 36);
        }
    }
    let (lab, k) = label(&bg);
    let mut border = vec![false; k as usize + 1];
    for x in 0..w {
        border[lab[x] as usize] = true;
    }
    for y in 0..h {
        border[lab[y * w] as usize] = true;
        border[lab[y * w + w - 1] as usize] = true;
    }
    border[0] = false;
    let outside = select(&lab, &border, w, h);
    let (gl, gk) = label(&green);
    let n = bincount(&gl, gk);
    let mut top_row = vec![usize::MAX; gk as usize + 1];
    for (i, &l) in gl.iter().enumerate() {
        if l != 0 && top_row[l as usize] == usize::MAX {
            top_row[l as usize] = i / w;
        }
    }
    let mut big: Vec<bool> = (0..=gk as usize).map(|i| i > 0 && n[i] > 30).collect();
    let mut base = vec![false; gk as usize + 1];
    for x in 0..w {
        base[gl[(h - 1) * w + x] as usize] = true;
    }
    base[0] = false;
    if base.iter().any(|&b| b) {
        let top = (1..=gk as usize)
            .filter(|&i| base[i])
            .map(|i| top_row[i])
            .min()
            .unwrap() as i64;
        for i in 1..=gk as usize {
            big[i] = big[i] && (base[i] || top_row[i] as i64 >= top - 10);
        }
    }
    let green = dilate(&select(&gl, &big, w, h), 2);
    let ch = outside.or(&green).not();
    (opening(&ch, 1), green)
}

/// NumPy's `polyfit(xs, ys, 1)`: (slope, intercept).
fn polyfit1(xs: &[f64], ys: &[f64]) -> Option<(f64, f64)> {
    let n = xs.len();
    if n == 0 {
        return None;
    }
    if n == 1 {
        // the least-norm answer of lstsq on NumPy's column-scaled system
        let (x, y) = (xs[0], ys[0]);
        return Some(if x == 0.0 {
            (0.0, y)
        } else {
            (y / (2.0 * x), y / 2.0)
        });
    }
    let nf = n as f64;
    let mx = xs.iter().sum::<f64>() / nf;
    let my = ys.iter().sum::<f64>() / nf;
    let (mut sxy, mut sxx) = (0f64, 0f64);
    for i in 0..n {
        sxy += (xs[i] - mx) * (ys[i] - my);
        sxx += (xs[i] - mx) * (xs[i] - mx);
    }
    let m = sxy / sxx;
    Some((m, my - m * mx))
}

/// `take2._band_line`: y = m x + b of the band's top edge where background sits right above it, snapped as it is.
pub fn band_line(ch: &Mask, green: &Mask) -> Option<(f64, f64)> {
    let (mut xs, mut ys) = (Vec::new(), Vec::new());
    for x in (0..green.w).step_by(8) {
        if let Some(y0) = (0..green.h).find(|&y| green.at(x, y))
            && !ch.at(x, y0.saturating_sub(30))
        {
            xs.push(x as f64);
            ys.push(y0 as f64);
        }
    }
    polyfit1(&xs, &ys).map(|(m, b)| (snap(m, 10), snap(b, 6)))
}

/// Python's `round(v, d)`: the double nearest `v` rounded to `d` decimals (13:14:10r).
fn snap(v: f64, d: usize) -> f64 {
    format!("{v:.d$}").parse().unwrap_or(v)
}

fn below_band(ch: &Mask, green: &Mask) -> f64 {
    let total = ch.count();
    if total == 0 {
        return 0.0;
    }
    let last = green.rows_any().iter().rposition(|&v| v).unwrap_or(0);
    let mut below = 0usize;
    for y in last + 1..ch.h {
        for x in 0..ch.w {
            below += ch.at(x, y) as usize;
        }
    }
    below as f64 / total as f64
}

struct Seg {
    magenta: Mask,
    cyan: Mask,
    blue: Mask,
    red: Mask,
}

fn seg_masks(seg: &Rgb) -> Seg {
    let f = |t: fn(i32, i32, i32) -> bool| {
        Mask::from_fn(seg.w, seg.h, |x, y| {
            let [r, g, b] = seg.at(x, y);
            t(r as i32, g as i32, b as i32)
        })
    };
    Seg {
        magenta: f(|r, g, b| r > 190 && g < 90 && b > 190),
        cyan: f(|r, g, b| r < 90 && g > 190 && b > 190),
        blue: f(|r, g, b| r < 80 && g < 80 && b > 170),
        red: f(|r, g, b| r > 190 && g < 70 && b < 70),
    }
}

/// Up to `n` largest components as (area, x0, y0, x1, y1), left to right.
fn components(m: &Mask, n: usize, min_px: usize) -> Vec<(usize, Box4)> {
    let (lab, k) = label(m);
    if k == 0 {
        return Vec::new();
    }
    let areas = bincount(&lab, k);
    let boxes = label_boxes(&lab, k, m.w);
    let mut order: Vec<usize> = (1..=k as usize).collect();
    // np.argsort(areas)[::-1]: largest first, of equal areas the later label first
    order.sort_by(|&a, &b| areas[b].cmp(&areas[a]).then(b.cmp(&a)));
    let mut out: Vec<(usize, Box4)> = order
        .into_iter()
        .take(n)
        .filter(|&i| areas[i] >= min_px)
        .map(|i| (areas[i], boxes[i]))
        .collect();
    out.sort_by_key(|c| c.1[0]);
    out
}

fn label_boxes(lab: &[u32], k: u32, w: usize) -> Vec<Box4> {
    let mut b = vec![[i64::MAX, i64::MAX, i64::MIN, i64::MIN]; k as usize + 1];
    for (i, &l) in lab.iter().enumerate() {
        if l != 0 {
            let (x, y) = ((i % w) as i64, (i / w) as i64);
            let e = &mut b[l as usize];
            e[0] = e[0].min(x);
            e[1] = e[1].min(y);
            e[2] = e[2].max(x + 1);
            e[3] = e[3].max(y + 1);
        }
    }
    b
}

fn pad(b: Box4, p: i64, w: usize, h: usize) -> Box4 {
    [
        (b[0] - p).max(0),
        (b[1] - p).max(0),
        (b[2] + p).min(w as i64),
        (b[3] + p).min(h as i64),
    ]
}

/// A white region with a dark pupil inside it.
fn eye_ok(rest: &Rgb, b: Box4) -> bool {
    let (x0, y0) = (b[0] as usize, b[1] as usize);
    let (pw, ph) = ((b[2] - b[0]).max(0) as usize, (b[3] - b[1]).max(0) as usize);
    let mut white = Mask::new(pw, ph);
    let mut dark = Mask::new(pw, ph);
    let mut pts: Vec<Pt> = Vec::new();
    for y in 0..ph {
        for x in 0..pw {
            let [r, g, bb] = rest.at(x0 + x, y0 + y);
            if r.min(g).min(bb) > 205 {
                white.set(x, y, true);
                pts.push((x as i32, y as i32));
            }
            dark.set(x, y, (r as u32 + g as u32 + bb as u32) < 260);
        }
    }
    if pts.len() < 30 {
        return false;
    }
    let hull = erode(&fill_convex(pw, ph, &convex_hull(&pts)), 2);
    hull.and(&dark).count() >= 12
}

/// numpy's sequential sum down a column of a window (axis 0 reductions add row after row).
fn skin_score(rest: &Rgb, x: usize, y: usize, mode: [f64; 3]) -> f64 {
    let mut sum = [0f64; 3];
    for yy in y - 3..y + 4 {
        for xx in x - 3..x + 4 {
            let p = rest.at(xx, yy);
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
        }
    }
    let mean = [sum[0] / 49.0, sum[1] / 49.0, sum[2] / 49.0];
    let mut sq = [0f64; 3];
    for yy in y - 3..y + 4 {
        for xx in x - 3..x + 4 {
            let p = rest.at(xx, yy);
            for c in 0..3 {
                let d = p[c] as f64 - mean[c];
                sq[c] += d * d;
            }
        }
    }
    let sd = [
        (sq[0] / 49.0).sqrt(),
        (sq[1] / 49.0).sqrt(),
        (sq[2] / 49.0).sqrt(),
    ];
    let a = (sd[0] + sd[1]) + sd[2];
    let b = ((mean[0] - mode[0]).abs() + (mean[1] - mode[1]).abs()) + (mean[2] - mode[2]).abs();
    a + b
}

/// Python's `range(a, b, step)` for positive steps.
fn prange(a: i64, b: i64, step: usize) -> impl Iterator<Item = i64> {
    (a..b.max(a)).step_by(step)
}

/// A slice `[a, b)` of a length-`n` axis as Python reads it (negative ends count from the far end).
fn pslice(a: i64, b: i64, n: usize) -> (usize, usize) {
    let n = n as i64;
    let f = |v: i64| if v < 0 { (v + n).max(0) } else { v.min(n) };
    let (a, b) = (f(a), f(b));
    (a as usize, b.max(a) as usize)
}

fn skin_point(
    rest: &Rgb,
    head: &Mask,
    avoid: &Mask,
    between: (i64, i64),
    xs: (i64, i64),
) -> Result<[i64; 2]> {
    let (y0, y1) = between;
    let (x0, x1) = xs;
    let (ya, yb) = pslice(y0, y1, rest.h);
    let (xa, xb) = pslice(x0, x1, rest.w);
    let mut region: Vec<[u8; 3]> = Vec::new();
    for y in ya..yb {
        for x in xa..xb {
            region.push(rest.at(x, y));
        }
    }
    let light: Vec<[u8; 3]> = region
        .iter()
        .copied()
        .filter(|p| p[0] as u32 + p[1] as u32 + p[2] as u32 > 300)
        .collect();
    let light = if light.is_empty() { region } else { light };
    if light.is_empty() {
        return Err(anyhow!(
            "no pixels between the eyes and the mouth to find the skin in"
        ));
    }
    let mut q: Vec<[u8; 3]> = light
        .iter()
        .map(|p| [p[0] / 12 * 12, p[1] / 12 * 12, p[2] / 12 * 12])
        .collect();
    q.sort();
    let (mut best_key, mut best_n, mut i) = (q[0], 0usize, 0usize);
    while i < q.len() {
        let mut j = i;
        while j < q.len() && q[j] == q[i] {
            j += 1;
        }
        if j - i > best_n {
            best_n = j - i;
            best_key = q[i];
        }
        i = j;
    }
    let mode = [
        best_key[0] as f64 + 6.0,
        best_key[1] as f64 + 6.0,
        best_key[2] as f64 + 6.0,
    ];
    let mut best: Option<[i64; 2]> = None;
    let mut best_score = 1e9;
    for y in prange(y0 + 4, y1 - 4, 4) {
        for x in prange(x0 + 4, x1 - 4, 4) {
            if !head.at(x as usize, y as usize) || avoid.any_in(x - 4, y - 4, x + 5, y + 5) {
                continue;
            }
            let score = skin_score(rest, x as usize, y as usize, mode);
            if score < best_score {
                best = Some([x, y]);
                best_score = score;
            }
        }
    }
    match best {
        Some(b) => Ok(b),
        None => reject("no flat skin area found on the face"),
    }
}

fn head_mask(s: &Seg, h: usize) -> Option<Mask> {
    let raw = s.magenta.or(&s.cyan).or(&s.blue).or(&s.red);
    let gap = py_round(0.008 * h as f64).max(4) as u32;
    let (lab, k) = label(&dilate(&raw, gap));
    if k == 0 {
        return None;
    }
    let n = bincount(&lab, k);
    let g = argmax(&n[1..]) as u32 + 1;
    let group = Mask {
        w: raw.w,
        h: raw.h,
        m: lab.iter().map(|&l| l == g).collect(),
    };
    let p = gap as usize + 2;
    let head = closing(&raw.and(&group).padded(p), gap).unpadded(p);
    Some(fill_holes(&head))
}

fn head_polygon(head: &Mask) -> Vec<Pt> {
    let cs = find_external(head);
    let mut best = 0;
    let mut best_a = f64::NEG_INFINITY;
    for (i, c) in cs.iter().enumerate() {
        let a = area(c);
        if a > best_a {
            best_a = a;
            best = i;
        }
    }
    approx_poly_dp(&cs[best], 5.0)
}

fn sip_front(rest: &Rgb, sip: &Rgb, head: &Mask, eyes: &[Box4]) -> Option<Vec<Pt>> {
    let (ch, _) = alpha(sip);
    let (w, h) = (rest.w, rest.h);
    let mut diff = Mask::from_fn(w, h, |x, y| {
        let (a, b) = (sip.at(x, y), rest.at(x, y));
        let d: i32 = (0..3).map(|c| (a[c] as i32 - b[c] as i32).abs()).sum();
        d > 90 && ch.at(x, y)
    });
    for e in eyes {
        let (ya, yb) = pslice((e[1] - 24).max(0), e[3] + 24, h);
        let (xa, xb) = pslice((e[0] - 24).max(0), e[2] + 24, w);
        diff.fill_rect(xa as i64, ya as i64, xb as i64, yb as i64, false);
    }
    let mut near = dilate(head, 160);
    let ymax = head.rows_any().iter().rposition(|&v| v).unwrap_or(0) as i64;
    near.fill_rect(0, ymax + 260, w as i64, h as i64, false);
    let m = closing(&opening(&diff.and(&near), 2), 6);
    let (lab, k) = label(&m);
    if k == 0 {
        return None;
    }
    let areas = bincount(&lab, k);
    let big = argmax(&areas[1..]) + 1;
    if (areas[big] as f64) < 0.04 * head.count() as f64 {
        return None;
    }
    let pts: Vec<Pt> = lab
        .iter()
        .enumerate()
        .filter(|&(_, &l)| l as usize == big)
        .map(|(i, _)| ((i % w) as i32, (i / w) as i32))
        .collect();
    Some(approx_poly_dp(&convex_hull(&pts), 4.0))
}

fn brows_above_eyes(brows: &[Box4], eyes: &[Box4]) -> Vec<Box4> {
    let mut out = Vec::new();
    for &[x0, y0, x1, mut y1] in brows {
        let under: Vec<&Box4> = eyes
            .iter()
            .filter(|e| x1.min(e[2]) > x0.max(e[0]))
            .collect();
        if under.iter().any(|e| (y0 + y1) as f64 / 2.0 >= e[1] as f64) {
            continue;
        }
        if !under.is_empty() {
            y1 = y1.min(under.iter().map(|e| e[1]).min().unwrap() - 2);
        }
        if y1 - y0 >= 6 {
            out.push([x0, y0, x1, y1]);
        }
    }
    out
}

struct Mouth {
    centre: [i64; 2],
    bx: Box4,
    poly: Vec<Pt>,
}

fn find_mouth(
    red: &Mask,
    head: &Mask,
    min_px: usize,
    drawing: &Rgb,
    eyes: &[Box4],
) -> Result<Mouth> {
    let (w, h) = (red.w, red.h);
    let mut eye_m = Mask::new(w, h);
    for e in eyes {
        eye_m.fill_rect(e[0], e[1], e[2], e[3], true);
    }
    let red = red.and_not(&eye_m);
    let (lab, k) = label(&red);
    let hw = head.cols_any().iter().filter(|&&v| v).count().max(1) as f64;
    let n = bincount(&lab, k);
    let boxes = label_boxes(&lab, k, w);
    let regs: Vec<(usize, Box4)> = (1..=k as usize)
        .filter(|&i| n[i] >= min_px)
        .map(|i| (i, boxes[i]))
        .collect();
    if regs.is_empty() {
        return reject("the mouth was not found");
    }
    let is_hair = |b: &Box4| (b[2] - b[0]) as f64 > HAIR_W * hw;
    let hair: Vec<&(usize, Box4)> = regs.iter().filter(|r| is_hair(&r.1)).collect();
    let rest: Vec<&(usize, Box4)> = regs.iter().filter(|r| !is_hair(&r.1)).collect();
    if rest.is_empty() {
        let mut pick = hair[0];
        for r in &hair[1..] {
            let a = |b: &Box4| (b[2] - b[0]) * (b[3] - b[1]);
            if a(&r.1) > a(&pick.1) {
                pick = r;
            }
        }
        let [x0, y0, x1, y1] = pick.1;
        let cx = (x0 + x1).div_euclid(2);
        let (ca, cb) = pslice((cx - 20).max(0), cx + 20, w);
        let yb = (0..h)
            .rev()
            .find(|&y| (ca..cb).any(|x| lab[y * w + x] > 0))
            .map(|y| y as i64)
            .unwrap_or(y1);
        let gap = 16.max((y1 - y0).div_euclid(4));
        return Ok(Mouth {
            centre: [cx, yb + gap],
            bx: [cx - 4, yb + gap - 4, cx + 4, yb + gap + 4],
            poly: Vec::new(),
        });
    }
    let mut low = rest[0];
    for r in &rest[1..] {
        if r.1[3] > low.1[3] {
            low = r;
        }
    }
    let mut keep = vec![false; k as usize + 1];
    for r in &rest {
        if r.1[3] > low.1[1] && r.1[1] < low.1[3] {
            keep[r.0] = true;
        }
    }
    let mut mask = select(&lab, &keep, w, h);
    let dark = Mask::from_fn(w, h, |x, y| {
        let p = drawing.at(x, y);
        (p[0] as u32 + p[1] as u32 + p[2] as u32) < 300
    })
    .and_not(&eye_m);
    let near = dilate(&mask, ((0.012 * drawing.h as f64) as u32).max(8));
    let (dl, dn) = label(&dark.and(&dilate(&near, 60)));
    let dcount = bincount(&dl, dn);
    let mut touches = vec![false; dn as usize + 1];
    for (i, &l) in dl.iter().enumerate() {
        if l != 0 && near.m[i] {
            touches[l as usize] = true;
        }
    }
    let msum = mask.count() as f64;
    let strokes_keep: Vec<bool> = (0..=dn as usize)
        .map(|j| j > 0 && touches[j] && dcount[j] as f64 <= 1.5 * msum)
        .collect();
    let strokes = select(&dl, &strokes_keep, w, h);
    if strokes.any() {
        mask = strokes;
    }
    let (x0, y0, x1, y1) = mask.bbox().unwrap();
    let cs = find_external(&dilate(&mask, 6));
    let c: Vec<Pt> = if cs.len() == 1 {
        cs[0].clone()
    } else {
        convex_hull(&cs.concat())
    };
    Ok(Mouth {
        centre: [(x0 + x1).div_euclid(2), (y0 + y1).div_euclid(2)],
        bx: [x0, y0, x1, y1],
        poly: approx_poly_dp(&c, 2.0),
    })
}

fn outer_share(head: &Mask, ch: &Mask) -> f64 {
    let edge = head.and_not(&erode(head, 2));
    let ne = edge.count();
    if ne == 0 {
        return 1.0;
    }
    let d = edt(&ch.m, ch.w, ch.h);
    let lim = OUTLINE_REACH * head.h as f64;
    let both = edge
        .m
        .iter()
        .zip(&d)
        .filter(|&(&e, &v)| e && (v as f64) < lim)
        .count();
    both as f64 / ne as f64
}

fn whole_top(head: &Mask, ch: &Mask, mouth_y1: i64) -> Mask {
    if outer_share(head, ch) >= ONE_SHAPE {
        return head.clone();
    }
    let h = head.h;
    let ymax = head.rows_any().iter().rposition(|&v| v).unwrap_or(0) as i64;
    let y_cut = ((mouth_y1 as f64 + BELOW_MOUTH * h as f64) as i64).min(ymax);
    let mut top = ch.clone();
    top.fill_rect(0, y_cut, ch.w as i64, h as i64, false);
    let (lab, k) = label(&top);
    let mut ids = vec![false; k as usize + 1];
    for (i, &l) in lab.iter().enumerate() {
        if head.m[i] {
            ids[l as usize] = true;
        }
    }
    ids[0] = false;
    head.or(&select(&lab, &ids, ch.w, h))
}

fn pts_json(p: &[Pt]) -> Value {
    Value::Array(p.iter().map(|&(x, y)| json!([x, y])).collect())
}

/// `measure(d)`: kit.json for the drawings in `d`; a rejection is an error holding [`Rejected`].
pub fn measure(d: &Path) -> Result<Value> {
    for p in ["rest", "hold", "seg"] {
        if !d.join(format!("{p}.png")).exists() {
            return reject(format!("missing drawing {p}"));
        }
    }
    let rest = load_rgb(&d.join("rest.png"), None)?;
    let (w, h) = (rest.w, rest.h);
    let (ch, green) = alpha(&rest);
    let green_n = green.count();
    if (green_n as f64) < 0.03 * (h * w) as f64 {
        return reject("no green table band in the base drawing");
    }
    let Some(band) = band_line(&ch, &green) else {
        return reject("the table band's edge could not be found");
    };
    let below = below_band(&ch, &green);
    if below > 0.06 {
        return reject(format!(
            "{} of the character shows below the table band, so it is not seated behind it",
            pct(below)
        ));
    }
    let seg = load_rgb(&d.join("seg.png"), Some((w, h)))?;
    let (dx, dy, _) = shift_between(&rest, &seg, (h as f64 * 0.55) as usize, h);
    if dx.abs() > 60.0 || dy.abs() > 60.0 {
        return reject("the segmentation drawing moved the character");
    }
    let seg = translate(&seg, dx, dy);
    let m = seg_masks(&seg);
    let Some(head) = head_mask(&m, h) else {
        return reject("the head was not found");
    };
    let (hx0, hy0, hx1, hy1) = head.bbox().unwrap();
    let head_n = head.count();
    let min_feat = ((head_n as f64 * 0.0008) as usize).max(40);
    let eyes = components(&m.cyan.and(&head), 2, min_feat);
    if eyes.len() != 2 {
        return reject("two eyes were not found");
    }
    let eye_boxes: Vec<Box4> = eyes.iter().map(|e| pad(e.1, 14, w, h)).collect();
    for b in &eye_boxes {
        if !eye_ok(&rest, *b) {
            return reject("an eye has no white with a pupil, so it cannot look around");
        }
    }
    let brows = components(&m.blue.and(&dilate(&head, 20)), 2, min_feat / 2);
    if brows.is_empty() {
        return reject("the eyebrows were not found");
    }
    let brow_boxes = brows_above_eyes(
        &brows.iter().map(|b| pad(b.1, 8, w, h)).collect::<Vec<_>>(),
        &eyes.iter().map(|e| e.1).collect::<Vec<_>>(),
    );
    let mouth = find_mouth(&m.red.and(&head), &head, min_feat / 2, &rest, &eye_boxes)?;
    let [mx0, my0, mx1, my1] = mouth.bx;
    let (ca, cb) = pslice((mouth.centre[0] - 20).max(0), mouth.centre[0] + 20, w);
    let col: Vec<bool> = (0..h).map(|y| (ca..cb).any(|x| head.at(x, y))).collect();
    let mut chin_y = my1;
    while chin_y + 1 < h as i64 && col[(chin_y + 1) as usize] {
        chin_y += 1;
    }
    let hh = chin_y - hy0;
    if !(0.2 * h as f64 <= hh as f64 && hh as f64 <= 0.6 * h as f64) {
        return reject(format!(
            "the head (crown to chin) is {} of the drawing's height, outside 20% to 60%",
            pct(hh as f64 / h as f64)
        ));
    }
    let mouth_w = ((mx1 - mx0) as f64 * 1.05).clamp(0.1 * hh as f64, 0.22 * hh as f64) as i64;
    let mut feats = Mask::new(w, h);
    for b in eye_boxes.iter().chain(&brow_boxes) {
        feats.fill_rect(b[0], b[1], b[2], b[3], true);
    }
    let (ya, yb) = pslice(my0 - 10, my1 + 10, h);
    let (xa, xb) = pslice(mx0 - 10, mx1 + 10, w);
    feats.fill_rect(xa as i64, ya as i64, xb as i64, yb as i64, true);
    let eye_bottom = eye_boxes.iter().map(|b| b[3]).max().unwrap();
    let face_x = (
        eye_boxes.iter().map(|b| b[0]).min().unwrap(),
        eye_boxes.iter().map(|b| b[2]).max().unwrap(),
    );
    let skin = skin_point(
        &rest,
        &head,
        &feats,
        (eye_bottom.min(my0 - 8), my0.max(eye_bottom + 16)),
        face_x,
    )?;
    let boxes = |v: &[Box4]| Value::Array(v.iter().map(|b| json!(b)).collect());
    let mut kit = json!({
        "version": 1,
        "facing": "right",
        "size": [w, h],
        "band": [band.0, band.1],
        "head_cut": pts_json(&head_polygon(&whole_top(&head, &ch, my1))),
        "head_box": [hx0, hy0, hx1, hy1],
        "nb_chin": [mouth.centre[0], chin_y],
        "features": {
            "eyes": boxes(&eye_boxes), "brows": boxes(&brow_boxes), "mouth_erase": pad(mouth.bx, 8, w, h),
            "mouth_poly": pts_json(&mouth.poly), "mouth": mouth.centre, "mouth_w": mouth_w, "skin": skin,
            "lash": false,
        },
        "poses": {"rest": "rest"},
        "sip_front": null,
        "dropped": [],
    });
    let mut dropped: Vec<String> = Vec::new();
    for p in &POSES[1..] {
        let f = d.join(format!("{p}.png"));
        if !f.exists() {
            continue;
        }
        let img = load_rgb(&f, Some((w, h)))?;
        let (dx, dy, resp) = shift_between(&rest, &img, 0, 1000.min(h));
        let required = REQUIRED.contains(p);
        if dx.abs() > 80.0 || dy.abs() > 80.0 || resp < 0.05 {
            if required {
                return reject(format!("the {p} drawing does not line up with the base"));
            }
            dropped.push(format!("{p}: does not line up"));
            continue;
        }
        let (_, g) = alpha(&img);
        if (g.count() as f64) < 0.5 * green_n as f64 {
            if required {
                return reject(format!("the {p} drawing lost the green table band"));
            }
            dropped.push(format!("{p}: lost the green table band"));
            continue;
        }
        if *p == "sip" {
            match sip_front(&rest, &translate(&img, dx, dy), &head, &eye_boxes) {
                None => {
                    dropped.push("sip: no hand and mug found over the head".into());
                    continue;
                }
                Some(poly) => kit["sip_front"] = pts_json(&poly),
            }
        }
        kit["poses"][*p] = json!(p);
    }
    let poses = kit["poses"].as_object_mut().unwrap();
    if !poses.contains_key("sip") {
        poses.remove("mid_sip");
    }
    if !poses.contains_key("raise") {
        poses.remove("mid");
    }
    if !poses.contains_key("hold") {
        return reject("no hold drawing");
    }
    kit["dropped"] = json!(dropped);
    Ok(kit)
}

/// `write(d)`: `d/kit.json` from the drawings in `d`.
pub fn write(d: &Path) -> Result<Value> {
    let kit = measure(d)?;
    std::fs::write(d.join("kit.json"), serde_json::to_string_pretty(&kit)?)?;
    Ok(kit)
}
