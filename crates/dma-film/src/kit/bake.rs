//! Implements 13:14:3, 13:14:3g, 13:3:1e, 13:3:1f, 13:3:3a, 13:3:3b, 13:14:10r: a kit's two film atlases baked in Rust,
//! step for step as `dma_studio.film.bake.bake_kit` (with `kit.load.rig`, `take2.make_rig`, `take2.head_split`,
//! `take2.build_poses`, `take3.build_head`, `take3.paint_out` and `take3.draw_mouth`): per seat the pose layers
//! (body, lap, front, over-head), the head with its features painted out, the face's small cells and the numbers
//! that place them, written as `dma-film::atlas` loads them.

use super::contour::{Pt, convex_hull, fill_convex};
use super::measure::{alpha, band_line};
use super::morph::{Mask, argmax, bincount, dilate, erode, label};
use super::phase::{Rgb, load_rgb, shift_between, translate};
use super::pil::{self, Canvas, Ink};
use anyhow::{Context, Result, anyhow};
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

pub const ATLAS_VERSION: &str = "atlas-1";
const LIDS: [(f64, &str); 3] = [(0.45, "0.45"), (0.6, "0.6"), (1.0, "1.0")];
const MOUTHS: [&str; 5] = ["closed", "small", "wide", "O", "smile"];
const MARGIN: usize = 2;
const LAYERS: [&str; 4] = ["body", "lap", "front", "over_head"];
const INK: (u8, u8, u8) = (40, 39, 40);
const MOUTH_DARK: (u8, u8, u8) = (96, 40, 42);
const TOOTH: (u8, u8, u8) = (250, 247, 240);
const TONGUE: (u8, u8, u8) = (214, 112, 110);
const LINE: i32 = 11;
const HEAD_OVERLAP: f64 = 8.0;
const SEAM_DEPTH: usize = 48;
const SEAM_OVERLAP: f64 = 6.0;
const HEAD_FEATHER: f64 = 24.0;
const OUTLINE_REACH: f64 = 0.02;
const HEAD_TURN_MAX: f64 = 7.0;
const PAD: usize = 600;

fn rgba(c: (u8, u8, u8)) -> Ink {
    [c.0, c.1, c.2, 255]
}

// ---------------------------------------------------------------- the built-in seats (take2.ADA, take2.BRAM)

struct RefSeat {
    head_cut: &'static [(f64, f64)],
    scale: f64,
    band_to: f64,
    x_at: (f64, f64),
    nb_chin: (f64, f64),
    eyes: [[f64; 4]; 2],
}

const ADA: RefSeat = RefSeat {
    head_cut: &[
        (400.0, 640.0),
        (520.0, 380.0),
        (700.0, 290.0),
        (1000.0, 320.0),
        (1170.0, 470.0),
        (1250.0, 700.0),
        (1230.0, 900.0),
        (1130.0, 965.0),
        (1010.0, 1000.0),
        (940.0, 1058.0),
        (860.0, 1012.0),
        (700.0, 965.0),
        (560.0, 945.0),
        (420.0, 885.0),
        (385.0, 700.0),
    ],
    scale: 0.29,
    band_to: 548.0,
    x_at: (1310.0, 498.0),
    nb_chin: (930.0, 1048.0),
    eyes: [[760.0, 715.0, 900.0, 805.0], [975.0, 712.0, 1105.0, 802.0]],
};

const BRAM: RefSeat = RefSeat {
    head_cut: &[
        (640.0, 300.0),
        (700.0, 150.0),
        (900.0, 140.0),
        (1150.0, 210.0),
        (1260.0, 380.0),
        (1240.0, 700.0),
        (1160.0, 760.0),
        (1100.0, 800.0),
        (1000.0, 900.0),
        (900.0, 952.0),
        (800.0, 930.0),
        (720.0, 860.0),
        (670.0, 700.0),
    ],
    scale: 0.29,
    band_to: 552.0,
    x_at: (560.0, 790.0),
    nb_chin: (950.0, 940.0),
    eyes: [[685.0, 582.0, 782.0, 655.0], [856.0, 582.0, 970.0, 658.0]],
};

fn f(v: &Value) -> f64 {
    v.as_f64().unwrap_or(0.0)
}

fn fv(v: &Value) -> Vec<f64> {
    v.as_array()
        .map(|a| a.iter().map(f).collect())
        .unwrap_or_default()
}

fn pts(v: &Value) -> Vec<(f64, f64)> {
    v.as_array()
        .map(|a| a.iter().map(|p| (f(&p[0]), f(&p[1]))).collect())
        .unwrap_or_default()
}

fn boxes(v: &Value) -> Vec<[i64; 4]> {
    v.as_array()
        .map(|a| {
            a.iter()
                .map(|b| [0, 1, 2, 3].map(|i| b[i].as_f64().unwrap_or(0.0) as i64))
                .collect()
        })
        .unwrap_or_default()
}

/// `kit.load.mirror`: the kit flipped left to right.
pub fn mirror(kit: &Value) -> Value {
    let w = f(&kit["size"][0]);
    let fx = |x: &Value| -> Value {
        match (x.as_i64(), x.as_f64()) {
            (Some(i), _) => json!(w as i64 - 1 - i),
            (None, Some(v)) => json!(w - 1.0 - v),
            _ => x.clone(),
        }
    };
    let pt = |p: &Value| json!([fx(&p[0]), p[1].clone()]);
    let num = |v: &Value, k: f64| -> Value {
        match v.as_i64() {
            Some(i) if k.fract() == 0.0 => json!(k as i64 - i),
            _ => json!(k - f(v)),
        }
    };
    let bx = |b: &Value| json!([num(&b[2], w), b[1].clone(), num(&b[0], w), b[3].clone()]);
    let mut out = kit.clone();
    let fe = &kit["features"];
    out["facing"] = json!(if kit["facing"] == "right" {
        "left"
    } else {
        "right"
    });
    let (m, b) = (f(&kit["band"][0]), f(&kit["band"][1]));
    out["band"] = json!([-m, m * (w - 1.0) + b]);
    out["head_cut"] = Value::Array(kit["head_cut"].as_array().unwrap().iter().map(pt).collect());
    out["head_box"] = bx(&kit["head_box"]);
    out["nb_chin"] = pt(&kit["nb_chin"]);
    out["sip_front"] = match kit.get("sip_front").and_then(|v| v.as_array()) {
        Some(a) if !a.is_empty() => Value::Array(a.iter().map(pt).collect()),
        _ => Value::Null,
    };
    let sorted = |v: &Value| {
        let mut b: Vec<Value> = v.as_array().unwrap().iter().map(bx).collect();
        b.sort_by(|p, q| f(&p[0]).partial_cmp(&f(&q[0])).unwrap());
        Value::Array(b)
    };
    let mut nf = fe.clone();
    nf["eyes"] = sorted(&fe["eyes"]);
    nf["brows"] = sorted(&fe["brows"]);
    nf["mouth_erase"] = bx(&fe["mouth_erase"]);
    nf["mouth"] = pt(&fe["mouth"]);
    nf["skin"] = pt(&fe["skin"]);
    if let Some(mp) = fe.get("mouth_poly").filter(|v| !v.is_null()) {
        nf["mouth_poly"] = Value::Array(mp.as_array().unwrap().iter().map(pt).collect());
    }
    out["features"] = nf;
    out
}

fn flip(img: &Rgb) -> Rgb {
    let mut px = Vec::with_capacity(img.px.len());
    for y in 0..img.h {
        for x in (0..img.w).rev() {
            px.extend_from_slice(&img.at(x, y));
        }
    }
    Rgb {
        w: img.w,
        h: img.h,
        px,
    }
}

/// The seat's numbers, `kit.load.char_cfg`.
struct Cfg {
    poses: Vec<(String, String)>,
    nb_chin: (f64, f64),
    head_cut: Vec<(f64, f64)>,
    scale: f64,
    band_to: f64,
    x_at: (f64, f64),
    sip_front: Option<Vec<(f64, f64)>>,
}

fn eye_to_chin(eyes: &[[f64; 4]], chin_y: f64) -> f64 {
    let mut s = 0f64;
    for b in eyes {
        s += (b[1] + b[3]) / 2.0;
    }
    chin_y - s / eyes.len() as f64
}

/// `kit.load.figure_top`.
fn figure_top(rest: &Rgb) -> Option<i64> {
    let (ch, _) = alpha(rest);
    let (lab, n) = label(&ch);
    let keep = if n > 0 {
        argmax(&bincount(&lab, n)[1..]) as u32 + 1
    } else {
        0
    };
    (0..rest.h)
        .find(|&y| {
            let c = (0..rest.w)
                .filter(|&x| {
                    if n > 0 {
                        lab[y * rest.w + x] == keep
                    } else {
                        ch.at(x, y)
                    }
                })
                .count();
            c > 6
        })
        .map(|y| y as i64)
}

fn char_cfg(kit: &Value, slot: usize, crown: Option<f64>) -> Cfg {
    let r = if slot == 0 { &ADA } else { &BRAM };
    let xs: Vec<f64> = r.head_cut.iter().map(|p| p.0).collect();
    let rcx = (xs.iter().cloned().fold(f64::INFINITY, f64::min)
        + xs.iter().cloned().fold(f64::NEG_INFINITY, f64::max))
        / 2.0;
    let screen_cx = r.x_at.1 + (rcx - r.x_at.0) * r.scale;
    let hb = fv(&kit["head_box"]);
    let (x0, y0, x1) = (hb[0], hb[1], hb[2]);
    let keyes: Vec<[f64; 4]> = kit["features"]["eyes"]
        .as_array()
        .unwrap()
        .iter()
        .map(|b| [f(&b[0]), f(&b[1]), f(&b[2]), f(&b[3])])
        .collect();
    let mut scale = eye_to_chin(&r.eyes, r.nb_chin.1) * r.scale
        / 1.0f64.max(eye_to_chin(&keyes, f(&kit["nb_chin"][1])));
    if let Some(sb) = kit
        .get("size_band")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
    {
        let (lo, hi) = (f(&sb[0]), f(&sb[1]));
        let (m, b) = (f(&kit["band"][0]), f(&kit["band"][1]));
        let span = m * (x0 + x1) / 2.0 + b - y0.min(crown.unwrap_or(y0));
        if span > 0.0 {
            scale = scale.max(lo / span).min(hi / span);
        }
    }
    if let Some(sb) = kit
        .get("scale_band")
        .and_then(|v| v.as_array())
        .filter(|a| !a.is_empty())
    {
        scale = scale.max(f(&sb[0])).min(f(&sb[1]));
    }
    let poses = kit["poses"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
        .collect();
    Cfg {
        poses,
        nb_chin: (f(&kit["nb_chin"][0]), f(&kit["nb_chin"][1])),
        head_cut: pts(&kit["head_cut"]),
        scale,
        band_to: r.band_to,
        x_at: ((x0 + x1) / 2.0, screen_cx),
        sip_front: kit
            .get("sip_front")
            .filter(|v| v.as_array().is_some_and(|a| !a.is_empty()))
            .map(pts),
    }
}

// ---------------------------------------------------------------- scipy and numpy pieces

/// Exact Euclidean distance (f64) from each `inside` pixel to the nearest outside one, as `distance_transform_edt`.
fn edt(inside: &Mask) -> Vec<f64> {
    const INF: f64 = 1e20;
    let (w, h) = (inside.w, inside.h);
    let mut d: Vec<f64> = inside
        .m
        .iter()
        .map(|&v| if v { INF } else { 0.0 })
        .collect();
    let pass = |data: &mut [f64], n: usize, stride: usize, count: usize, step: usize| {
        let mut v = vec![0usize; n];
        let mut z = vec![0f64; n + 1];
        let mut g = vec![0f64; n];
        for c in 0..count {
            let base = c * step;
            for i in 0..n {
                g[i] = data[base + i * stride];
            }
            let mut k = 0usize;
            v[0] = 0;
            z[0] = -INF;
            z[1] = INF;
            for q in 1..n {
                loop {
                    let p = v[k];
                    let s = ((g[q] + (q * q) as f64) - (g[p] + (p * p) as f64))
                        / (2.0 * q as f64 - 2.0 * p as f64);
                    if s <= z[k] {
                        if k == 0 {
                            v[0] = q;
                            z[0] = -INF;
                            z[1] = INF;
                            break;
                        }
                        k -= 1;
                        continue;
                    }
                    k += 1;
                    v[k] = q;
                    z[k] = s;
                    z[k + 1] = INF;
                    break;
                }
            }
            k = 0;
            for q in 0..n {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                let p = v[k];
                data[base + q * stride] = (q as f64 - p as f64).powi(2) + g[p];
            }
        }
    };
    pass(&mut d, w, 1, h, w);
    pass(&mut d, h, w, w, 1);
    d.iter().map(|&v| v.sqrt()).collect()
}

/// numpy's pairwise sum of a short float array.
fn np_sum(a: &[f64]) -> f64 {
    let n = a.len();
    if n < 8 {
        return a.iter().fold(0.0, |s, &v| s + v);
    }
    let mut r = [0f64; 8];
    r.copy_from_slice(&a[..8]);
    let full = n - n % 8;
    let mut i = 8;
    while i < full {
        for k in 0..8 {
            r[k] += a[i + k];
        }
        i += 8;
    }
    let mut res = ((r[0] + r[1]) + (r[2] + r[3])) + ((r[4] + r[5]) + (r[6] + r[7]));
    for &v in &a[full..] {
        res += v;
    }
    res
}

/// `ndimage.gaussian_filter(a, sigma)` (truncate 4, mode reflect), rows then columns as scipy runs its axes.
fn gaussian(a: &[f64], w: usize, h: usize, sigma: f64) -> Vec<f64> {
    let r = (4.0 * sigma + 0.5) as i64;
    let phi: Vec<f64> = (-r..=r)
        .map(|x| (-0.5 / (sigma * sigma) * (x * x) as f64).exp())
        .collect();
    let s = np_sum(&phi);
    let wts: Vec<f64> = phi.iter().map(|v| v / s).collect();
    let c = r as usize;
    let refl = |i: i64, n: i64| -> usize {
        // scipy's "reflect": d c b a | a b c d | d c b a
        let p = 2 * n;
        let mut k = i.rem_euclid(p);
        if k >= n {
            k = p - 1 - k;
        }
        k as usize
    };
    let line = |get: &dyn Fn(usize) -> f64, n: usize, out: &mut dyn FnMut(usize, f64)| {
        for i in 0..n {
            let mut acc = get(i) * wts[c];
            for j in (1..=c).rev() {
                let lo = refl(i as i64 - j as i64, n as i64);
                let hi = refl(i as i64 + j as i64, n as i64);
                acc += (get(hi) + get(lo)) * wts[c - j];
            }
            out(i, acc);
        }
    };
    let mut tmp = vec![0f64; w * h];
    for x in 0..w {
        line(&|y| a[y * w + x], h, &mut |y, v| tmp[y * w + x] = v);
    }
    let mut out = vec![0f64; w * h];
    for y in 0..h {
        line(&|x| tmp[y * w + x], w, &mut |x, v| out[y * w + x] = v);
    }
    out
}

/// `np.gradient(a)`: (d/dy, d/dx).
fn gradient(a: &[f64], w: usize, h: usize) -> (Vec<f64>, Vec<f64>) {
    let mut gy = vec![0f64; w * h];
    let mut gx = vec![0f64; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            gy[i] = if h < 2 {
                0.0
            } else if y == 0 {
                a[i + w] - a[i]
            } else if y == h - 1 {
                a[i] - a[i - w]
            } else {
                (a[i + w] - a[i - w]) / 2.0
            };
            gx[i] = if w < 2 {
                0.0
            } else if x == 0 {
                a[i + 1] - a[i]
            } else if x == w - 1 {
                a[i] - a[i - 1]
            } else {
                (a[i + 1] - a[i - 1]) / 2.0
            };
        }
    }
    (gy, gx)
}

fn poly_mask(w: usize, h: usize, poly: &[(f64, f64)]) -> Mask {
    let mut c = Canvas::new(w, h, 1);
    pil::polygon(&mut c, poly, Some([255; 4]), None, 1);
    Mask {
        w,
        h,
        m: c.px.iter().map(|&v| v > 0).collect(),
    }
}

// ---------------------------------------------------------------- take2.head_split, take3.paint_out

struct Split {
    zone: Mask,
    alpha: Vec<u8>,
    under: Mask,
    core: Mask,
}

fn head_split(rest: &Rgb, cfg: &Cfg) -> Split {
    let (w, h) = (rest.w, rest.h);
    let mut zone = poly_mask(w, h, &cfg.head_cut);
    let mut grown = dilate(&zone, 28);
    let zmax = zone.rows_any().iter().rposition(|&v| v).unwrap_or(0) as i64;
    grown.fill_rect(0, zmax - 150, w as i64, h as i64, false);
    zone = zone.or(&grown);
    let (ch, _) = alpha(rest);
    let head = zone.and(&ch);
    let inside = edt(&ch);
    let thick = OUTLINE_REACH * h as f64;
    let dz = edt(&zone.not());
    let body = Mask {
        w,
        h,
        m: (0..w * h)
            .map(|i| ch.m[i] && !zone.m[i] && dz[i] > thick)
            .collect(),
    };
    let cut = if body.any() {
        let db = edt(&body.not());
        Mask {
            w,
            h,
            m: (0..w * h)
                .map(|i| head.m[i] && db[i] <= thick + 4.0)
                .collect(),
        }
    } else {
        Mask::new(w, h)
    };
    let mut under = Mask::new(w, h);
    let mut alpha_f: Vec<f64> = head.m.iter().map(|&v| v as u8 as f64).collect();
    if cut.any() {
        let d = edt(&cut.not());
        let tan = (HEAD_TURN_MAX.to_radians().tan()) as f32;
        let (cx, cy) = (cfg.nb_chin.0 as f32, cfg.nb_chin.1 as f32);
        let g = gaussian(&inside, w, h, 3.0);
        let (gy, gx) = gradient(&g, w, h);
        for i in 0..w * h {
            if !head.m[i] {
                continue;
            }
            let (x, y) = ((i % w) as f32, (i / w) as f32);
            let (rx, ry) = (x - cx, y - cy);
            let r = rx.hypot(ry);
            let reach = r * tan;
            let lim = ((HEAD_FEATHER as f32 + reach) + HEAD_OVERLAP as f32) as f64;
            let mut u = d[i] < lim;
            if u {
                let across = (gx[i] * -(ry as f64) + gy[i] * rx as f64).abs()
                    / (gx[i].hypot(gy[i]) * r as f64).max(1e-6);
                u = (inside[i] > reach as f64 * across + 4.0)
                    || (d[i] < HEAD_FEATHER + HEAD_OVERLAP);
            }
            under.m[i] = u;
            if u {
                alpha_f[i] = (d[i] / HEAD_FEATHER).clamp(0.0, 1.0);
            }
        }
        for i in 0..w * h {
            alpha_f[i] *= head.m[i] as u8 as f64;
        }
    }
    let core = erode(&zone, HEAD_OVERLAP as u32).and_not(&under);
    let alpha = alpha_f
        .iter()
        .map(|&a| (a * 255.0).round_ties_even() as u8)
        .collect();
    Split {
        zone,
        alpha,
        under,
        core,
    }
}

struct Eye {
    bx: [i64; 4],
    hull: Mask,
    center: (f64, f64),
    r: f64,
}

struct Face {
    eyes: Vec<Eye>,
    brows: Vec<(Canvas, i64, i64)>,
    mouth: (f64, f64),
    mouth_w: f64,
    skin: [u8; 3],
    lash: bool,
}

fn median7(rest: &Rgb, x: i64, y: i64) -> [u8; 3] {
    let mut out = [0u8; 3];
    for c in 0..3 {
        let mut v: Vec<u8> = Vec::with_capacity(49);
        for yy in y - 3..y + 4 {
            for xx in x - 3..x + 4 {
                v.push(rest.at(xx as usize, yy as usize)[c]);
            }
        }
        v.sort();
        out[c] = v[24];
    }
    out
}

fn paint_out(rest0: &Rgb, kit: &Value) -> (Rgb, Face) {
    let mut rest = rest0.clone();
    let (w, h) = (rest.w, rest.h);
    let fe = &kit["features"];
    let sk = (f(&fe["skin"][0]) as i64, f(&fe["skin"][1]) as i64);
    let skin = median7(&rest, sk.0, sk.1);
    let dark = Mask::from_fn(w, h, |x, y| {
        let p = rest0.at(x, y);
        (p[0] as u32 + p[1] as u32 + p[2] as u32) < 260
    });
    let mut eyes = Vec::new();
    for b in boxes(&fe["eyes"]) {
        let [x0, y0, x1, y1] = b;
        let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut pts_: Vec<Pt> = Vec::new();
        for y in 0..bh {
            for x in 0..bw {
                let p = rest.at(x0 as usize + x, y0 as usize + y);
                if p[0].min(p[1]).min(p[2]) > 205 {
                    pts_.push((x as i32, y as i32));
                }
            }
        }
        let whole = fill_convex(bw, bh, &convex_hull(&pts_));
        let hull = erode(&whole, 2);
        let pup = Mask::from_fn(bw, bh, |x, y| {
            hull.at(x, y) && dark.at(x0 as usize + x, y0 as usize + y)
        });
        let (mut sy, mut sx, mut n) = (0f64, 0f64, 0usize);
        for y in 0..bh {
            for x in 0..bw {
                if pup.at(x, y) {
                    sy += y as f64;
                    sx += x as f64;
                    n += 1;
                }
            }
        }
        let (cy, cx) = (sy / n as f64, sx / n as f64);
        let r = (n as f64 / std::f64::consts::PI).sqrt() * 1.02;
        let spot = dilate(&pup, 4).and(&whole);
        for y in 0..bh {
            for x in 0..bw {
                if spot.at(x, y) {
                    let i = ((y0 as usize + y) * w + x0 as usize + x) * 3;
                    rest.px[i..i + 3].copy_from_slice(&[250, 249, 246]);
                }
            }
        }
        eyes.push(Eye {
            bx: b,
            hull,
            center: (x0 as f64 + cx, y0 as f64 + cy),
            r,
        });
    }
    let mut brows = Vec::new();
    for [x0, y0, x1, y1] in boxes(&fe["brows"]) {
        let (bw, bh) = ((x1 - x0) as usize, (y1 - y0) as usize);
        let mut m = Mask::from_fn(bw, bh, |x, y| dark.at(x0 as usize + x, y0 as usize + y));
        let (lab, n) = label(&m);
        if n > 0 {
            let keep = argmax(&bincount(&lab, n)[1..]) as u32 + 1;
            m = Mask {
                w: bw,
                h: bh,
                m: lab.iter().map(|&l| l == keep).collect(),
            };
        }
        let m = dilate(&m, 2);
        let mut spr = Canvas::new(bw, bh, 4);
        for y in 0..bh {
            for x in 0..bw {
                let p = rest.at(x0 as usize + x, y0 as usize + y);
                let o = (y * bw + x) * 4;
                spr.px[o..o + 4].copy_from_slice(&[
                    p[0],
                    p[1],
                    p[2],
                    if m.at(x, y) { 255 } else { 0 },
                ]);
            }
        }
        for y in 0..bh {
            for x in 0..bw {
                if m.at(x, y) {
                    let i = ((y0 as usize + y) * w + x0 as usize + x) * 3;
                    rest.px[i..i + 3].copy_from_slice(&skin);
                }
            }
        }
        brows.push((spr, x0, y0));
    }
    let me = boxes(&Value::Array(vec![fe["mouth_erase"].clone()]))[0];
    let [x0, y0, x1, y1] = me;
    let (pw, ph) = ((x1 - x0) as usize, (y1 - y0) as usize);
    let md = Mask::from_fn(pw, ph, |x, y| {
        let p = rest.at(x0 as usize + x, y0 as usize + y);
        let s = p[0] as i32 + p[1] as i32 + p[2] as i32;
        let blush =
            (p[0] as i32 - 205).abs() + (p[1] as i32 - 140).abs() + (p[2] as i32 - 120).abs();
        s < 300 || blush < 60
    });
    let mut erase = dilate(&md, 3);
    if let Some(mp) = fe.get("mouth_poly").filter(|v| !v.is_null()) {
        let poly = pts(mp);
        let pm = if poly.len() >= 3 {
            poly_mask(w, h, &poly)
        } else {
            Mask::new(w, h)
        };
        erase = Mask::from_fn(pw, ph, |x, y| {
            erase.at(x, y) && pm.at(x0 as usize + x, y0 as usize + y)
        });
    }
    for y in 0..ph {
        for x in 0..pw {
            if erase.at(x, y) {
                let i = ((y0 as usize + y) * w + x0 as usize + x) * 3;
                rest.px[i..i + 3].copy_from_slice(&skin);
            }
        }
    }
    let _ = h;
    let face = Face {
        eyes,
        brows,
        mouth: (f(&fe["mouth"][0]), f(&fe["mouth"][1])),
        mouth_w: f(&fe["mouth_w"]),
        skin,
        lash: fe.get("lash").and_then(|v| v.as_bool()).unwrap_or(false),
    };
    (rest, face)
}

// ---------------------------------------------------------------- take2.build_poses

/// An RGBA layer `w` by `h`.
struct Layer {
    w: usize,
    h: usize,
    px: Vec<u8>,
}

fn layer_of(img: &Rgb, m: &Mask) -> Layer {
    let mut px = Vec::with_capacity(img.w * img.h * 4);
    for i in 0..img.w * img.h {
        px.extend_from_slice(&img.px[i * 3..i * 3 + 3]);
        px.push(if m.m[i] { 255 } else { 0 });
    }
    Layer {
        w: img.w,
        h: img.h,
        px,
    }
}

/// Python's `round` of a float to an int (half to even).
fn pyround(v: f64) -> i64 {
    v.round_ties_even() as i64
}

fn lap(img: &Rgb, body_m: &Mask, m: f64, b: f64) -> Layer {
    let (w, h) = (img.w, img.h);
    let mut px = vec![0u8; w * h * 4];
    let yl = |x: usize| (m * x as f64 + b) as i64;
    let cols: Vec<usize> = (0..w)
        .filter(|&x| 0 < yl(x) - 34 && yl(x) - 34 < h as i64 && body_m.at(x, (yl(x) - 34) as usize))
        .collect();
    if cols.is_empty() {
        return Layer { w, h, px };
    }
    let (x0, x1) = (cols[0], *cols.last().unwrap());
    let samp: Vec<[i32; 3]> = cols
        .iter()
        .map(|&x| {
            let p = img.at(x, (yl(x) - 34) as usize);
            [p[0] as i32, p[1] as i32, p[2] as i32]
        })
        .collect();
    let sum = |p: &[i32; 3]| p[0] + p[1] + p[2];
    let mut coat: Vec<[i32; 3]> = samp
        .iter()
        .copied()
        .filter(|p| sum(p) > 250 && p[0].min(p[1]).min(p[2]) < 190)
        .collect();
    if coat.is_empty() {
        coat = if samp.iter().any(|p| sum(p) > 250) {
            samp.iter().copied().filter(|p| sum(p) > 250).collect()
        } else {
            samp
        };
    }
    let q: Vec<[i32; 3]> = coat
        .iter()
        .map(|p| [p[0] / 16 * 16, p[1] / 16 * 16, p[2] / 16 * 16])
        .collect();
    let mut counts: BTreeMap<[i32; 3], usize> = BTreeMap::new();
    for k in &q {
        *counts.entry(*k).or_default() += 1;
    }
    let mut key = *counts.keys().next().unwrap();
    let mut best = 0;
    for (k, &n) in &counts {
        if n > best {
            best = n;
            key = *k;
        }
    }
    let mut s = [0f64; 3];
    let mut n = 0usize;
    for (p, k) in coat.iter().zip(&q) {
        if *k == key {
            for c in 0..3 {
                s[c] += p[c] as f64;
            }
            n += 1;
        }
    }
    let main = [
        (s[0] / n as f64) as u8,
        (s[1] / n as f64) as u8,
        (s[2] / n as f64) as u8,
    ];
    for x in x0..=x1 {
        let y0 = yl(x) - 20;
        let col = if x - x0 < 9 || x1 - x < 9 {
            [44, 44, 44]
        } else {
            main
        };
        for y in y0.max(0) as usize..h {
            let o = (y * w + x) * 4;
            px[o..o + 3].copy_from_slice(&col);
            px[o + 3] = 255;
        }
    }
    Layer { w, h, px }
}

struct Pose {
    layers: Vec<(&'static str, Layer)>,
    line: (f64, f64),
}

fn pad_rgb(img: &Rgb) -> Rgb {
    let mut px = img.px.clone();
    let last = img.px[(img.h - 1) * img.w * 3..].to_vec();
    for _ in 0..PAD {
        px.extend_from_slice(&last);
    }
    Rgb {
        w: img.w,
        h: img.h + PAD,
        px,
    }
}

fn pad_mask(m: &Mask, v: bool) -> Mask {
    let mut mm = m.m.clone();
    mm.extend(std::iter::repeat_n(v, m.w * PAD));
    Mask {
        w: m.w,
        h: m.h + PAD,
        m: mm,
    }
}

fn build_poses(
    imgs: &BTreeMap<String, Rgb>,
    cfg: &Cfg,
    split: &Split,
    under_rgb: &Rgb,
) -> Result<Vec<(String, Pose)>> {
    let rest = &imgs[&cfg
        .poses
        .iter()
        .find(|p| p.0 == "rest")
        .ok_or_else(|| anyhow!("no rest pose"))?
        .1];
    let (w, h) = (rest.w, rest.h);
    let mut out = Vec::new();
    for (pose, fname) in &cfg.poses {
        let mut img = imgs[fname].clone();
        if pose != "rest" {
            let (dx, dy, _) = shift_between(rest, &img, 0, 1000.min(h));
            img = translate(&img, dx, dy);
        }
        let (mut ch, green) = alpha(&img);
        let (m, b) = band_line(&ch, &green)
            .ok_or_else(|| anyhow!("the {pose} drawing has no table band edge"))?;
        for x in 0..w {
            let y = pyround(m * x as f64 + b);
            if y - 30 >= 0 && y - 30 < h as i64 && !ch.at(x, (y - 30) as usize) {
                for yy in (y - 30).max(0)..(y + 3).min(h as i64) {
                    ch.set(x, yy as usize, false);
                }
            }
        }
        let mut edge = Mask::new(w, h);
        for x in 0..w {
            let y = pyround(m * x as f64 + b);
            if y + 26 < h as i64 && y + 26 >= 0 && green.at(x, (y + 26) as usize) {
                for yy in (y - 16).max(0)..(y + 6).min(h as i64) {
                    edge.set(x, yy as usize, true);
                }
            }
            if 0 <= y && y < h as i64 {
                let g0 =
                    (y as usize..(y as usize + SEAM_DEPTH).min(h)).position(|yy| green.at(x, yy));
                if let Some(g0) = g0 {
                    for yy in (y - 16).max(0)..(y + g0 as i64).min(h as i64) {
                        edge.set(x, yy as usize, true);
                    }
                }
            }
        }
        let mut body_m = Mask::from_fn(w, h, |x, y| {
            let i = y * w + x;
            ch.m[i]
                && (y as f64) < m * x as f64 + b + SEAM_OVERLAP
                && !split.core.m[i]
                && !edge.m[i]
        });
        let mut sip_m = None;
        if pose == "sip" {
            let poly = cfg
                .sip_front
                .as_ref()
                .ok_or_else(|| anyhow!("a sip pose without a sip_front"))?;
            let sm = poly_mask(w, h, poly).and(&ch);
            body_m = body_m.or(&sm.and(&split.zone));
            sip_m = Some(sm);
        }
        let keep = match &sip_m {
            Some(sm) => split.under.and_not(sm),
            None => split.under.clone(),
        };
        for i in 0..w * h {
            if keep.m[i] {
                img.px[i * 3..i * 3 + 3].copy_from_slice(&under_rgb.px[i * 3..i * 3 + 3]);
            }
        }
        body_m = body_m.or(&keep);
        let below = Mask::from_fn(w, h, |x, y| y as f64 >= m * x as f64 + b);
        let img = pad_rgb(&img);
        let ch = pad_mask(&ch, false);
        let below = pad_mask(&below, true);
        let edge = pad_mask(&edge, false);
        let body_m = pad_mask(&body_m, false);
        let mut layers = vec![
            ("body", layer_of(&img, &body_m)),
            ("lap", lap(&img, &body_m, m, b)),
        ];
        let front_m = ch.and(&below).and_not(&edge);
        layers.push(("front", layer_of(&img, &front_m)));
        if let Some(sm) = &sip_m {
            layers.push(("over_head", layer_of(&img, &pad_mask(sm, false))));
        }
        out.push((
            pose.clone(),
            Pose {
                layers,
                line: (m, b),
            },
        ));
    }
    Ok(out)
}

// ---------------------------------------------------------------- cells

struct Cells {
    dir: std::path::PathBuf,
    index: Map<String, Value>,
}

impl Cells {
    fn new(dir: &Path) -> Result<Cells> {
        std::fs::create_dir_all(dir.join("cells"))?;
        Ok(Cells {
            dir: dir.to_path_buf(),
            index: Map::new(),
        })
    }

    fn put(
        &mut self,
        name: &str,
        px: &[u8],
        w: usize,
        h: usize,
        c: usize,
        x: i64,
        y: i64,
    ) -> Result<String> {
        std::fs::write(self.dir.join("cells").join(format!("{name}.raw")), px)?;
        self.index
            .insert(name.into(), json!({"x": x, "y": y, "w": w, "h": h, "c": c}));
        Ok(name.into())
    }
}

/// `bake.crop`: the box of the visible pixels grown by `margin` (colour under zero alpha kept).
fn crop(px: &[u8], w: usize, h: usize, margin: usize) -> (Vec<u8>, usize, usize, i64, i64) {
    let (mut r0, mut r1, mut c0, mut c1) = (usize::MAX, 0usize, usize::MAX, 0usize);
    for y in 0..h {
        for x in 0..w {
            if px[(y * w + x) * 4 + 3] > 0 {
                r0 = r0.min(y);
                r1 = r1.max(y);
                c0 = c0.min(x);
                c1 = c1.max(x);
            }
        }
    }
    if r0 == usize::MAX {
        return (vec![0; 4], 1, 1, 0, 0);
    }
    let (y0, y1) = (r0.saturating_sub(margin), (r1 + margin + 1).min(h));
    let (x0, x1) = (c0.saturating_sub(margin), (c1 + margin + 1).min(w));
    let mut out = Vec::with_capacity((y1 - y0) * (x1 - x0) * 4);
    for y in y0..y1 {
        out.extend_from_slice(&px[(y * w + x0) * 4..(y * w + x1) * 4]);
    }
    (out, x1 - x0, y1 - y0, x0 as i64, y0 as i64)
}

/// numpy's `linspace(a, b, n)`.
fn linspace(a: f64, b: f64, n: usize) -> Vec<f64> {
    let step = (b - a) / (n - 1) as f64;
    let mut v: Vec<f64> = (0..n).map(|i| i as f64 * step + a).collect();
    v[n - 1] = b;
    v
}

/// `bake.lid_cell`.
fn lid_cell(bx: [i64; 4], hull: &Mask, skin: [u8; 3], lash: bool, lid: f64) -> Canvas {
    let (w, h) = ((bx[2] - bx[0]) as usize, (bx[3] - bx[1]) as usize);
    let mut la = Canvas::new(w, h, 4);
    let rows: Vec<usize> = (0..h).filter(|&y| (0..w).any(|x| hull.at(x, y))).collect();
    let (top, bot) = (rows[0] as f64, *rows.last().unwrap() as f64);
    let yl = top + (bot - top + 4.0) * lid.min(1.0);
    for y in 0..h {
        for x in 0..w {
            if hull.at(x, y) && y as f64 <= yl {
                la.px[(y * w + x) * 4..(y * w + x) * 4 + 4]
                    .copy_from_slice(&[skin[0], skin[1], skin[2], 255]);
            }
        }
    }
    let cols: Vec<usize> = (0..w).filter(|&x| (0..h).any(|y| hull.at(x, y))).collect();
    let (cmin, cmax) = (cols[0] as f64, *cols.last().unwrap() as f64);
    let xs = linspace(cmin - 2.0, cmax + 2.0, 24);
    let mid = (cmin + cmax) / 2.0;
    let half = (cmax - cmin) / 2.0 + 2.0;
    let bow = if lid > 0.9 { 7.0 } else { 3.0 };
    let base = yl.min(bot - 2.0);
    let p: Vec<(f64, f64)> = xs
        .iter()
        .map(|&x| (x, base + bow * (1.0 - ((x - mid) / half).powi(2))))
        .collect();
    pil::line(&mut la, &p, rgba(INK), LINE, true);
    if lash && lid > 0.9 {
        let l = p[p.len() - 1];
        pil::line(
            &mut la,
            &[(l.0, l.1), (l.0 + 10.0, l.1 - 6.0)],
            rgba(INK),
            LINE - 2,
            false,
        );
    }
    la
}

/// `bake.ellipse_mask`.
fn ellipse_mask(w: usize, h: usize) -> Canvas {
    let mut c = Canvas::new(w + 3, h + 3, 1);
    pil::ellipse(
        &mut c,
        [1.0, 1.0, 1.0 + w as f64, 1.0 + h as f64],
        Some([255; 4]),
        None,
        1,
    );
    c
}

fn sizes(d: f64) -> std::ops::Range<i64> {
    ((d as i64) - 1).max(0)..(d as i64) + 3
}

/// `take3.draw_mouth`.
fn draw_mouth(d: &mut Canvas, c: (f64, f64), w: f64, shape: &str) {
    let (cx, cy) = c;
    let hw = w / 2.0;
    if shape == "closed" || shape == "smile" {
        let k = if shape == "closed" { 0.0 } else { 0.16 };
        let sx = if shape == "closed" { 0.78 } else { 1.0 };
        let p: Vec<(f64, f64)> = linspace(-1.0, 1.0, 17)
            .iter()
            .map(|&s| (cx + s * hw * sx, cy + k * w * (1.0 - s * s) - k * w * 0.4))
            .collect();
        pil::line(d, &p, rgba(INK), LINE, true);
        return;
    }
    if shape == "O" {
        let (rx, ry) = (w * 0.2, w * 0.25);
        pil::ellipse(
            d,
            [cx - rx, cy - ry, cx + rx, cy + ry],
            Some(rgba(MOUTH_DARK)),
            Some(rgba(INK)),
            LINE - 2,
        );
        return;
    }
    let (rx, h) = if shape == "small" {
        (hw * 0.62, w * 0.2)
    } else {
        (hw * 0.92, w * 0.42)
    };
    let ss = linspace(-1.0, 1.0, 21);
    let top: Vec<(f64, f64)> = ss
        .iter()
        .map(|&s| (cx + s * rx, cy - h * 0.18 - 0.06 * h * s * s))
        .collect();
    let bot: Vec<(f64, f64)> = ss
        .iter()
        .map(|&s| {
            (
                cx + s * rx,
                cy - h * 0.18 + h * (0f64.max(1.0 - s * s)).sqrt(),
            )
        })
        .collect();
    let mut poly = top.clone();
    poly.extend(bot.iter().rev());
    pil::polygon(d, &poly, Some(rgba(MOUTH_DARK)), None, 1);
    if shape == "wide" {
        let band = h * 0.24;
        let tb: Vec<(f64, f64)> = top
            .iter()
            .zip(&bot)
            .map(|(&(x, yt), &(_, yb))| (x, yb.min(yt + band)))
            .collect();
        let mut tp = top.clone();
        tp.extend(tb.iter().rev());
        pil::polygon(d, &tp, Some(rgba(TOOTH)), None, 1);
        let tl: Vec<(f64, f64)> = top
            .iter()
            .zip(&bot)
            .map(|(&(x, yt), &(_, yb))| (x, yt.max(yb - h * 0.3)))
            .collect();
        let mut tg: Vec<(f64, f64)> = tl[4..tl.len() - 4].to_vec();
        tg.extend(bot[4..bot.len() - 4].iter().rev());
        pil::polygon(d, &tg, Some(rgba(TONGUE)), None, 1);
    }
    pil::polygon(d, &poly, None, Some(rgba(INK)), LINE - 2);
}

fn digest(kit_dir: &Path, kit: &Value) -> Result<String> {
    let mut names: Vec<String> = kit["poses"]
        .as_object()
        .unwrap()
        .values()
        .filter_map(|v| v.as_str().map(String::from))
        .collect();
    names.sort();
    names.dedup();
    let mut h = Sha256::new();
    let mut files = vec!["kit.json".to_string()];
    files.extend(names.iter().map(|n| format!("{n}.png")));
    for name in files {
        h.update(name.as_bytes());
        h.update([0u8]);
        h.update(std::fs::read(kit_dir.join(&name)).with_context(|| format!("reading {name}"))?);
    }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// One seat's atlas (`bake.bake_character`) into `out`.
fn bake_seat(
    out: &Path,
    slot: usize,
    kit_dir: &Path,
    kit0: &Value,
    name: &str,
    key: &str,
) -> Result<Value> {
    let kit = if (slot == 0) == (kit0["facing"] == "right") {
        kit0.clone()
    } else {
        mirror(kit0)
    };
    let flipped = kit["facing"] != kit0["facing"];
    let mut imgs: BTreeMap<String, Rgb> = BTreeMap::new();
    for v in kit["poses"].as_object().unwrap().values() {
        let n = v.as_str().unwrap().to_string();
        if let std::collections::btree_map::Entry::Vacant(e) = imgs.entry(n) {
            let img = load_rgb(&kit_dir.join(format!("{}.png", e.key())), None)?;
            e.insert(if flipped { flip(&img) } else { img });
        }
    }
    let rest_name = kit["poses"]["rest"]
        .as_str()
        .ok_or_else(|| anyhow!("no rest pose"))?
        .to_string();
    let rest = imgs[&rest_name].clone();
    let crown = if kit
        .get("size_band")
        .and_then(|v| v.as_array())
        .is_some_and(|a| !a.is_empty())
    {
        Some(match kit.get("crown_y").and_then(|v| v.as_f64()) {
            Some(c) => c as i64 as f64,
            None => figure_top(&rest)
                .map(|v| v as f64)
                .unwrap_or(f(&kit["head_box"][1]) as i64 as f64),
        })
    } else {
        None
    };
    let cfg = char_cfg(&kit, slot, crown);
    let split = head_split(&rest, &cfg);
    let (painted, face) = paint_out(&rest, &kit);
    let poses = build_poses(&imgs, &cfg, &split, &painted)?;

    if out.exists() {
        std::fs::remove_dir_all(out)?;
    }
    let mut cells = Cells::new(out)?;
    let mut pj = Map::new();
    for (p, pose) in &poses {
        let mut lj = Map::new();
        for layer in LAYERS {
            if let Some((_, l)) = pose.layers.iter().find(|(n, _)| *n == layer) {
                let (c, cw, chh, x, y) = crop(&l.px, l.w, l.h, MARGIN);
                lj.insert(
                    layer.into(),
                    json!(cells.put(&format!("{p}_{layer}"), &c, cw, chh, 4, x, y)?),
                );
            }
        }
        pj.insert(p.clone(), Value::Object(lj));
    }
    let (w, h) = (rest.w, rest.h);
    let mut head = Vec::with_capacity(w * h * 4);
    for i in 0..w * h {
        head.extend_from_slice(&painted.px[i * 3..i * 3 + 3]);
        head.push(split.alpha[i]);
    }
    let (hc, hcw, hch, hx, hy) = crop(&head, w, h, MARGIN);
    let head_cell = cells.put("head", &hc, hcw, hch, 4, hx, hy)?;
    // the face's cells
    let mut masks: BTreeMap<String, Canvas> = BTreeMap::new();
    let mut eyes = Vec::new();
    for (k, e) in face.eyes.iter().enumerate() {
        let mut lids = Map::new();
        for (lv, tag) in LIDS {
            let c = lid_cell(e.bx, &e.hull, face.skin, face.lash, lv);
            let n = cells.put(&format!("face_eye{k}_lid{tag}"), &c.px, c.w, c.h, 4, 0, 0)?;
            lids.insert(tag.into(), json!(n));
        }
        for dw in sizes(2.0 * e.r) {
            for dh in sizes(2.08 * e.r) {
                masks
                    .entry(format!("{dw}x{dh}"))
                    .or_insert_with(|| ellipse_mask(dw as usize, dh as usize));
            }
        }
        for dw in sizes(0.6 * e.r) {
            for dh in sizes(0.6 * e.r) {
                masks
                    .entry(format!("{dw}x{dh}"))
                    .or_insert_with(|| ellipse_mask(dw as usize, dh as usize));
            }
        }
        let hull: Vec<u8> = e.hull.m.iter().map(|&v| if v { 255 } else { 0 }).collect();
        let hn = cells.put(
            &format!("face_eye{k}_hull"),
            &hull,
            e.hull.w,
            e.hull.h,
            1,
            0,
            0,
        )?;
        eyes.push(json!({"box": e.bx, "center": [e.center.0, e.center.1], "r": e.r, "hull": hn, "lids": lids}));
    }
    let mut brows = Vec::new();
    for (k, (spr, x0, y0)) in face.brows.iter().enumerate() {
        let n = cells.put(&format!("face_brow{k}"), &spr.px, spr.w, spr.h, 4, 0, 0)?;
        brows.push(json!({"cell": n, "x": x0, "y": y0}));
    }
    let mut mouths = Map::new();
    for shape in MOUTHS {
        let mut lay = Canvas::new(w, h, 4);
        draw_mouth(&mut lay, face.mouth, face.mouth_w, shape);
        let (c, cw, chh, x, y) = crop(&lay.px, w, h, 0);
        mouths.insert(
            shape.into(),
            json!(cells.put(&format!("face_mouth_{shape}"), &c, cw, chh, 4, x, y)?),
        );
    }
    let mut ellipses = Map::new();
    for (k, m) in &masks {
        ellipses.insert(
            k.clone(),
            json!(cells.put(&format!("ellipse_{k}"), &m.px, m.w, m.h, 1, -1, -1)?),
        );
    }
    let lines: Map<String, Value> = poses
        .iter()
        .map(|(p, pose)| (p.clone(), json!([pose.line.0, pose.line.1])))
        .collect();
    let first = &poses[0].1.layers[0].1;
    let can_sip = kit0["poses"].get("sip").is_some()
        && kit0
            .get("sip_front")
            .is_some_and(|v| v.as_array().is_some_and(|a| !a.is_empty()));
    let atlas = json!({
        "atlas_version": ATLAS_VERSION, "kind": "character", "name": name, "key": key,
        "facing": if slot == 0 { "right" } else { "left" },
        "slot": slot, "scale": cfg.scale, "band_to": cfg.band_to, "x_at": [cfg.x_at.0, cfg.x_at.1],
        "nb_chin": [cfg.nb_chin.0, cfg.nb_chin.1], "lines": lines,
        "size": [first.w, first.h],
        "head": {"cell": head_cell, "size": [w, h]},
        "poses": pj, "sip": can_sip, "raise": kit0["poses"].get("raise").is_some(),
        "eyes": eyes, "brows": brows, "mouths": mouths, "skin": face.skin, "lash": face.lash,
        "ellipses": ellipses, "cells": cells.index,
    });
    std::fs::write(
        out.join("atlas.json"),
        serde_json::to_string_pretty(&atlas)?,
    )?;
    Ok(atlas)
}

/// `bake.bake_kit`: `OUT-right` (the left seat) and `OUT-left` (the right seat) of the kit in `kit_dir`.
pub fn bake_kit(kit_dir: &Path, out: &Path) -> Result<Vec<Value>> {
    let kit: Value = serde_json::from_slice(
        &std::fs::read(kit_dir.join("kit.json")).context("reading kit.json")?,
    )?;
    let key = digest(kit_dir, &kit)?;
    let parent = kit_dir
        .parent()
        .and_then(|p| p.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let name = format!(
        "{parent}/{}",
        kit_dir
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    );
    let base = out
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut metas = Vec::new();
    for (slot, facing) in [(0usize, "right"), (1, "left")] {
        let dir = out.with_file_name(format!("{base}-{facing}"));
        metas.push(bake_seat(
            &dir,
            slot,
            kit_dir,
            &kit,
            &name,
            &format!("{key}-{facing}"),
        )?);
    }
    Ok(metas)
}
