//! Implements 13:14:10q: the drawings as `dma_studio.kit.measure` reads and aligns them: Pillow's `convert("RGB")`
//! and Lanczos resize, OpenCV's 8-bit RGB-to-grey, `phaseCorrelate` and a nearest `warpAffine` shift.

use crate::cv::{Taps, reduce_rgb};
use anyhow::{Context, Result};
use rustfft::FftPlanner;
use rustfft::num_complex::Complex;
use std::path::Path;

/// An 8-bit RGB picture, row after row.
#[derive(Clone, Debug)]
pub struct Rgb {
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Rgb {
    #[inline]
    pub fn at(&self, x: usize, y: usize) -> [u8; 3] {
        let i = (y * self.w + x) * 3;
        [self.px[i], self.px[i + 1], self.px[i + 2]]
    }
}

/// `load_rgb`: the PNG as RGB (alpha dropped), resized by Pillow's Lanczos to `size` when it differs.
pub fn load_rgb(p: &Path, size: Option<(usize, usize)>) -> Result<Rgb> {
    let im = image::open(p)
        .with_context(|| format!("reading {}", p.display()))?
        .to_rgb8();
    let (w, h) = (im.width() as usize, im.height() as usize);
    let img = Rgb {
        w,
        h,
        px: im.into_raw(),
    };
    match size {
        Some((tw, th)) if (tw, th) != (w, h) => Ok(resize(&img, tw, th)),
        _ => Ok(img),
    }
}

/// Pillow's `resize(size, LANCZOS)` of an RGB picture (horizontal pass first; a pass whose size is unchanged is
/// the identity).
pub fn resize(img: &Rgb, tw: usize, th: usize) -> Rgb {
    let tx = Taps::new(img.w, tw);
    let ty = Taps::new(img.h, th);
    let mut out = vec![0u8; tw * th * 3];
    let canvas = |x: usize, y: usize| img.at(x, y);
    reduce_rgb(&canvas, &tx, &ty, &mut out, tw, (0, tw), (0, th));
    Rgb {
        w: tw,
        h: th,
        px: out,
    }
}

/// `cv2.cvtColor(RGB2GRAY)` of rows `[y0, y1)`, as float.
pub fn gray(img: &Rgb, y0: usize, y1: usize) -> Vec<f64> {
    let mut g = Vec::with_capacity((y1 - y0) * img.w);
    for y in y0..y1 {
        for x in 0..img.w {
            let [r, gg, b] = img.at(x, y);
            g.push(
                ((r as u32 * 4899 + gg as u32 * 9617 + b as u32 * 1868 + (1 << 13)) >> 14) as f64,
            );
        }
    }
    g
}

/// `cv::getOptimalDFTSize`: the least 2^a 3^b 5^c not below `n`.
pub fn optimal_dft_size(n: usize) -> usize {
    let mut m = n.max(1);
    loop {
        let mut k = m;
        for f in [2, 3, 5] {
            while k.is_multiple_of(f) {
                k /= f;
            }
        }
        if k == 1 {
            return m;
        }
        m += 1;
    }
}

fn fft2(buf: &mut [Complex<f64>], w: usize, h: usize, inverse: bool) {
    let mut planner = FftPlanner::<f64>::new();
    let fr = if inverse {
        planner.plan_fft_inverse(w)
    } else {
        planner.plan_fft_forward(w)
    };
    for row in buf.chunks_mut(w) {
        fr.process(row);
    }
    let fc = if inverse {
        planner.plan_fft_inverse(h)
    } else {
        planner.plan_fft_forward(h)
    };
    let mut col = vec![Complex::new(0.0, 0.0); h];
    for x in 0..w {
        for y in 0..h {
            col[y] = buf[y * w + x];
        }
        fc.process(&mut col);
        for y in 0..h {
            buf[y * w + x] = col[y];
        }
    }
}

/// `cv2.phaseCorrelate(g0, g1)` of two `w` by `h` grey pictures: ((dx, dy), response).
pub fn phase_correlate(g0: &[f64], g1: &[f64], w: usize, h: usize) -> (f64, f64, f64) {
    let (n, m) = (optimal_dft_size(w), optimal_dft_size(h));
    let pad = |g: &[f64]| {
        let mut b = vec![Complex::new(0.0, 0.0); n * m];
        for y in 0..h {
            for x in 0..w {
                b[y * n + x] = Complex::new(g[y * w + x], 0.0);
            }
        }
        b
    };
    let (mut f1, mut f2) = (pad(g0), pad(g1));
    fft2(&mut f1, n, m, false);
    fft2(&mut f2, n, m, false);
    let eps = f32::EPSILON as f64;
    let mut c: Vec<Complex<f64>> = f1
        .iter()
        .zip(&f2)
        .map(|(a, b)| {
            let p = a * b.conj();
            let mag = p.norm();
            p * (mag / (mag * mag + eps))
        })
        .collect();
    fft2(&mut c, n, m, true);
    let re: Vec<f64> = c.iter().map(|v| v.re).collect();
    // OpenCV's fftShift: quadrants of xMid by yMid swap; an odd last row or column stays
    let (xm, ym) = (n >> 1, m >> 1);
    let mut s = re.clone();
    for y in 0..2 * ym {
        for x in 0..2 * xm {
            let (sx, sy) = ((x + xm) % (2 * xm), (y + ym) % (2 * ym));
            s[y * n + x] = re[sy * n + sx];
        }
    }
    let mut peak = (0usize, 0usize);
    let mut best = f64::NEG_INFINITY;
    for y in 0..m {
        for x in 0..n {
            if s[y * n + x] > best {
                best = s[y * n + x];
                peak = (x, y);
            }
        }
    }
    let (minr, maxr) = (peak.1.saturating_sub(2), (peak.1 + 2).min(m - 1));
    let (minc, maxc) = (peak.0.saturating_sub(2), (peak.0 + 2).min(n - 1));
    let (mut cx, mut cy, mut sum) = (0f64, 0f64, 0f64);
    for y in minr..=maxr {
        for x in minc..=maxc {
            let v = s[y * n + x];
            cx += x as f64 * v;
            cy += y as f64 * v;
            sum += v;
        }
    }
    let resp = sum / (n * m) as f64;
    let sum = sum + f64::EPSILON;
    (n as f64 / 2.0 - cx / sum, m as f64 / 2.0 - cy / sum, resp)
}

/// `shift_between(ref, img, rows)`: (dx, dy, response) moving `img` onto `ref` over rows `[y0, y1)`.
pub fn shift_between(r: &Rgb, img: &Rgb, y0: usize, y1: usize) -> (f64, f64, f64) {
    phase_correlate(&gray(r, y0, y1), &gray(img, y0, y1), r.w, y1 - y0)
}

/// `translate(img, dx, dy)`: OpenCV's nearest warp by (-dx, -dy) (an `np.float32` matrix, 10-bit fixed point),
/// the colour at (6, 6) outside.
pub fn translate(img: &Rgb, dx: f64, dy: f64) -> Rgb {
    let shift = |d: f64| {
        let d = d as f32 as f64;
        let v = (d * 1024.0).round_ties_even() as i64 + 512;
        v.div_euclid(1024)
    };
    let (sx, sy) = (shift(dx), shift(dy));
    let border = img.at(6, 6);
    let mut px = Vec::with_capacity(img.px.len());
    for y in 0..img.h as i64 {
        for x in 0..img.w as i64 {
            let (u, v) = (x + sx, y + sy);
            let c = if u >= 0 && v >= 0 && (u as usize) < img.w && (v as usize) < img.h {
                img.at(u as usize, v as usize)
            } else {
                border
            };
            px.extend_from_slice(&c);
        }
    }
    Rgb {
        w: img.w,
        h: img.h,
        px,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dft_sizes() {
        assert_eq!(optimal_dft_size(720), 720);
        assert_eq!(optimal_dft_size(721), 729);
        assert_eq!(optimal_dft_size(1201), 1215);
    }

    #[test]
    fn a_shifted_picture_is_found_shifted() {
        let (w, h) = (90, 64);
        let f = |x: i64, y: i64| {
            (((x * 7 + y * 13) % 31) as f64) * if (x / 9 + y / 7) % 2 == 0 { 1.0 } else { 3.0 }
        };
        let a: Vec<f64> = (0..h * w)
            .map(|i| f((i % w) as i64, (i / w) as i64))
            .collect();
        let b: Vec<f64> = (0..h * w)
            .map(|i| f((i % w) as i64 - 5, (i / w) as i64 + 3))
            .collect();
        let (dx, dy, resp) = phase_correlate(&a, &b, w, h);
        assert!(
            (dx - 5.0).abs() < 0.5 && (dy + 3.0).abs() < 0.5,
            "{dx} {dy}"
        );
        assert!(resp > 0.1, "{resp}");
    }
}
