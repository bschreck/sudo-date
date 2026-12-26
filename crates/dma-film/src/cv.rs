//! Implements 13:14:2, 13:14:8b, 13:14:8f: the image arithmetic of the Python renderer, redone so the same inputs give the
//! same bytes: OpenCV 5's bilinear `warpAffine` and `remap` (float32 weights, rounded half to even), Pillow's
//! `alpha_composite` (its 7-bit fixed point) and Pillow's Lanczos reduction (22-bit fixed point, horizontal pass
//! first, rounded to 8 bits between the passes), plus a float Gaussian blur and an exact Euclidean distance
//! transform for the rim field (13:14:3b).

/// An RGBA picture placed at (`x`, `y`) in some larger space; pixels outside it read as clear.
#[derive(Clone, Debug, Default)]
pub struct Rgba {
    pub x: i32,
    pub y: i32,
    pub w: usize,
    pub h: usize,
    pub px: Vec<u8>,
}

impl Rgba {
    pub fn new(x: i32, y: i32, w: usize, h: usize) -> Self {
        Rgba {
            x,
            y,
            w,
            h,
            px: vec![0; w * h * 4],
        }
    }

    #[inline]
    pub fn get(&self, x: i32, y: i32) -> [u8; 4] {
        let (lx, ly) = (x - self.x, y - self.y);
        if lx < 0 || ly < 0 || lx as usize >= self.w || ly as usize >= self.h {
            return [0; 4];
        }
        let i = (ly as usize * self.w + lx as usize) * 4;
        [self.px[i], self.px[i + 1], self.px[i + 2], self.px[i + 3]]
    }

    #[inline]
    pub fn at(&self, lx: usize, ly: usize) -> &[u8] {
        let i = (ly * self.w + lx) * 4;
        &self.px[i..i + 4]
    }

    #[inline]
    pub fn at_mut(&mut self, lx: usize, ly: usize) -> &mut [u8] {
        let i = (ly * self.w + lx) * 4;
        &mut self.px[i..i + 4]
    }

    pub fn x1(&self) -> i32 {
        self.x + self.w as i32
    }

    pub fn y1(&self) -> i32 {
        self.y + self.h as i32
    }

    pub fn rect(&self) -> Rect {
        Rect {
            x0: self.x,
            y0: self.y,
            x1: self.x1(),
            y1: self.y1(),
        }
    }

    /// The box of the pixels that are not clear, in the picture's own space.
    pub fn visible(&self) -> Rect {
        let mut r = Rect::EMPTY;
        for ly in 0..self.h {
            let row = &self.px[ly * self.w * 4..(ly + 1) * self.w * 4];
            let mut first = None;
            let mut last = 0;
            for lx in 0..self.w {
                if row[lx * 4 + 3] != 0 {
                    if first.is_none() {
                        first = Some(lx);
                    }
                    last = lx;
                }
            }
            if let Some(f) = first {
                r = r.union(Rect {
                    x0: self.x + f as i32,
                    y0: self.y + ly as i32,
                    x1: self.x + last as i32 + 1,
                    y1: self.y + ly as i32 + 1,
                });
            }
        }
        r
    }
}

/// A box, `x1` and `y1` excluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
}

impl Rect {
    pub const EMPTY: Rect = Rect {
        x0: i32::MAX,
        y0: i32::MAX,
        x1: i32::MIN,
        y1: i32::MIN,
    };

    pub fn is_empty(&self) -> bool {
        self.x0 >= self.x1 || self.y0 >= self.y1
    }

    pub fn union(&self, o: Rect) -> Rect {
        if o.is_empty() {
            return *self;
        }
        if self.is_empty() {
            return o;
        }
        Rect {
            x0: self.x0.min(o.x0),
            y0: self.y0.min(o.y0),
            x1: self.x1.max(o.x1),
            y1: self.y1.max(o.y1),
        }
    }

    pub fn grow(&self, m: i32) -> Rect {
        if self.is_empty() {
            return *self;
        }
        Rect {
            x0: self.x0 - m,
            y0: self.y0 - m,
            x1: self.x1 + m,
            y1: self.y1 + m,
        }
    }

    pub fn clip(&self, o: Rect) -> Rect {
        Rect {
            x0: self.x0.max(o.x0),
            y0: self.y0.max(o.y0),
            x1: self.x1.min(o.x1),
            y1: self.y1.min(o.y1),
        }
    }

    pub fn w(&self) -> usize {
        (self.x1 - self.x0).max(0) as usize
    }

    pub fn h(&self) -> usize {
        (self.y1 - self.y0).max(0) as usize
    }
}

/// Bilinear sample of a straight-alpha RGBA picture at (`sx`, `sy`) the way OpenCV 5 does it for 8-bit pictures with
/// a clear constant border: float32 weights, each channel rounded half to even.
#[inline]
pub fn bilinear(src: &Rgba, sx: f32, sy: f32) -> [u8; 4] {
    let fx0 = sx.floor();
    let fy0 = sy.floor();
    let ix = fx0 as i32;
    let iy = fy0 as i32;
    let fx = sx - fx0;
    let fy = sy - fy0;
    let lx = ix - src.x;
    let ly = iy - src.y;
    let (p00, p01, p10, p11);
    if lx >= 0 && ly >= 0 && ((lx + 1) as usize) < src.w && ((ly + 1) as usize) < src.h {
        let i = (ly as usize * src.w + lx as usize) * 4;
        let j = i + src.w * 4;
        let s = &src.px;
        p00 = [s[i], s[i + 1], s[i + 2], s[i + 3]];
        p01 = [s[i + 4], s[i + 5], s[i + 6], s[i + 7]];
        p10 = [s[j], s[j + 1], s[j + 2], s[j + 3]];
        p11 = [s[j + 4], s[j + 5], s[j + 6], s[j + 7]];
    } else {
        if lx < -1 || ly < -1 || lx >= src.w as i32 || ly >= src.h as i32 {
            return [0; 4];
        }
        p00 = src.get(ix, iy);
        p01 = src.get(ix + 1, iy);
        p10 = src.get(ix, iy + 1);
        p11 = src.get(ix + 1, iy + 1);
    }
    if p00 == [0; 4] && p01 == [0; 4] && p10 == [0; 4] && p11 == [0; 4] {
        return [0; 4];
    }
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w01 = fx * (1.0 - fy);
    let w10 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let mut o = [0u8; 4];
    for c in 0..4 {
        let v =
            p00[c] as f32 * w00 + p01[c] as f32 * w01 + p10[c] as f32 * w10 + p11[c] as f32 * w11;
        o[c] = v.round_ties_even().clamp(0.0, 255.0) as u8;
    }
    o
}

/// `bilinear` reading its four pixels through `tap`.
#[inline]
pub fn bilinear_by(tap: impl Fn(i32, i32) -> [u8; 4], sx: f32, sy: f32) -> [u8; 4] {
    let fx0 = sx.floor();
    let fy0 = sy.floor();
    let (ix, iy) = (fx0 as i32, fy0 as i32);
    let (fx, fy) = (sx - fx0, sy - fy0);
    let (p00, p01, p10, p11) = (
        tap(ix, iy),
        tap(ix + 1, iy),
        tap(ix, iy + 1),
        tap(ix + 1, iy + 1),
    );
    if p00 == [0; 4] && p01 == [0; 4] && p10 == [0; 4] && p11 == [0; 4] {
        return [0; 4];
    }
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w01 = fx * (1.0 - fy);
    let w10 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let mut o = [0u8; 4];
    for c in 0..4 {
        let v =
            p00[c] as f32 * w00 + p01[c] as f32 * w01 + p10[c] as f32 * w10 + p11[c] as f32 * w11;
        o[c] = v.round_ties_even().clamp(0.0, 255.0) as u8;
    }
    o
}

/// The inverse of a 2x3 affine matrix, as OpenCV's `invertAffineTransform`.
pub fn invert_affine(m: [f64; 6]) -> [f64; 6] {
    let mut m = m;
    let d = m[0] * m[4] - m[1] * m[3];
    let d = if d != 0.0 { 1.0 / d } else { 0.0 };
    let a11 = m[4] * d;
    let a22 = m[0] * d;
    m[0] = a11;
    m[1] *= -d;
    m[3] *= -d;
    m[4] = a22;
    let b1 = -m[0] * m[2] - m[1] * m[5];
    let b2 = -m[3] * m[2] - m[4] * m[5];
    m[2] = b1;
    m[5] = b2;
    m
}

/// OpenCV's `getRotationMatrix2D(center, deg, 1)`.
pub fn rotation(cx: f64, cy: f64, deg: f64) -> [f64; 6] {
    let a = deg * (std::f64::consts::PI / 180.0);
    let (al, be) = (a.cos(), a.sin());
    [
        al,
        be,
        (1.0 - al) * cx - be * cy,
        -be,
        al,
        be * cx + (1.0 - al) * cy,
    ]
}

/// `cv2.warpAffine(src, m, ..., INTER_LINEAR, border clear)` over the output box `out` only.
pub fn warp_affine(src: &Rgba, m: [f64; 6], out: Rect) -> Rgba {
    let inv = invert_affine(m);
    let mut o = Rgba::new(out.x0, out.y0, out.w(), out.h());
    for ly in 0..out.h() {
        let y = (out.y0 + ly as i32) as f64;
        for lx in 0..out.w() {
            let x = (out.x0 + lx as i32) as f64;
            let sx = (inv[0] * x + inv[1] * y + inv[2]) as f32;
            let sy = (inv[3] * x + inv[4] * y + inv[5]) as f32;
            let p = bilinear(src, sx, sy);
            o.at_mut(lx, ly).copy_from_slice(&p);
        }
    }
    o
}

const PB: u32 = 7;

#[inline]
fn shift_div255(a: u32) -> u32 {
    ((a >> 8) + a) >> 8
}

/// Pillow's `alpha_composite`: `src` over `dst`, in place.
#[inline]
pub fn over(dst: &mut [u8], src: &[u8]) {
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst[0] = src[0];
        dst[1] = src[1];
        dst[2] = src[2];
        dst[3] = 255;
        return;
    }
    let blend = dst[3] as u32 * (255 - sa);
    let outa255 = sa * 255 + blend;
    let coef1 = sa * 255 * 255 * (1 << PB) / outa255;
    let coef2 = 255 * (1 << PB) - coef1;
    for c in 0..3 {
        let tmp = src[c] as u32 * coef1 + dst[c] as u32 * coef2;
        dst[c] = (shift_div255(tmp + (0x80 << PB)) >> PB) as u8;
    }
    dst[3] = shift_div255(outa255 + 0x80) as u8;
}

/// `over` for a destination whose alpha is 255 (the canvas): the colour only.
#[inline]
pub fn over_opaque(dst: &mut [u8; 3], src: &[u8]) {
    let sa = src[3] as u32;
    if sa == 0 {
        return;
    }
    if sa == 255 {
        dst.copy_from_slice(&src[..3]);
        return;
    }
    let outa255 = sa * 255 + 255 * (255 - sa);
    let coef1 = sa * 255 * 255 * (1 << PB) / outa255;
    let coef2 = 255 * (1 << PB) - coef1;
    for c in 0..3 {
        let tmp = src[c] as u32 * coef1 + dst[c] as u32 * coef2;
        dst[c] = (shift_div255(tmp + (0x80 << PB)) >> PB) as u8;
    }
}

// ---------------------------------------------------------------- Lanczos

const RPB: u32 = 22;

fn sinc(x: f64) -> f64 {
    if x == 0.0 {
        return 1.0;
    }
    let x = x * std::f64::consts::PI;
    x.sin() / x
}

fn lanczos(x: f64) -> f64 {
    if (-3.0..3.0).contains(&x) {
        sinc(x) * sinc(x / 3.0)
    } else {
        0.0
    }
}

/// Pillow's Lanczos coefficients from `insize` to `outsize` samples: per output sample its first input and its
/// fixed-point weights.
#[derive(Clone, Debug)]
pub struct Taps {
    pub first: Vec<usize>,
    pub weights: Vec<Vec<i32>>,
}

impl Taps {
    pub fn new(insize: usize, outsize: usize) -> Taps {
        let scale = insize as f64 / outsize as f64;
        let fs = scale.max(1.0);
        let support = 3.0 * fs;
        let mut first = Vec::with_capacity(outsize);
        let mut weights = Vec::with_capacity(outsize);
        for xx in 0..outsize {
            let center = (xx as f64 + 0.5) * scale;
            let ss = 1.0 / fs;
            let xmin = ((center - support + 0.5) as i64).max(0) as usize;
            let xmax = (((center + support + 0.5) as i64).min(insize as i64) as usize) - xmin;
            let k: Vec<f64> = (0..xmax)
                .map(|x| lanczos((x as f64 + xmin as f64 - center + 0.5) * ss))
                .collect();
            let ww: f64 = k.iter().sum();
            let k: Vec<i32> = k
                .iter()
                .map(|&v| {
                    let v = if ww != 0.0 { v / ww } else { v };
                    if v < 0.0 {
                        (-0.5 + v * (1u64 << RPB) as f64) as i32
                    } else {
                        (0.5 + v * (1u64 << RPB) as f64) as i32
                    }
                })
                .collect();
            first.push(xmin);
            weights.push(k);
        }
        Taps { first, weights }
    }

    /// The output samples whose taps read any input in `[a, b)`.
    pub fn touching(&self, a: usize, b: usize) -> (usize, usize) {
        let mut lo = usize::MAX;
        let mut hi = 0;
        for (o, (&f, w)) in self.first.iter().zip(&self.weights).enumerate() {
            if f < b && f + w.len() > a {
                lo = lo.min(o);
                hi = hi.max(o + 1);
            }
        }
        if lo == usize::MAX { (0, 0) } else { (lo, hi) }
    }
}

#[inline]
fn clip8(v: i32) -> u8 {
    (v >> RPB).clamp(0, 255) as u8
}

/// Pillow's Lanczos reduction of an RGB canvas (read through `canvas(x, y)`) for the output box
/// `[ox0, ox1) x [oy0, oy1)` only, written into `out`, which holds output rows `oy0..oy1`, `ow` pixels wide.
#[allow(clippy::too_many_arguments)]
pub fn reduce_rgb(
    canvas: &dyn Fn(usize, usize) -> [u8; 3],
    tx: &Taps,
    ty: &Taps,
    out: &mut [u8],
    ow: usize,
    (ox0, ox1): (usize, usize),
    (oy0, oy1): (usize, usize),
) {
    if ox0 >= ox1 || oy0 >= oy1 {
        return;
    }
    // rows of the horizontal pass that the vertical taps of these output rows read
    let r0 = ty.first[oy0];
    let r1 = (oy0..oy1)
        .map(|y| ty.first[y] + ty.weights[y].len())
        .max()
        .unwrap();
    let cols = ox1 - ox0;
    let mut tmp = vec![0u8; (r1 - r0) * cols * 3];
    for (ri, r) in (r0..r1).enumerate() {
        for (ci, x) in (ox0..ox1).enumerate() {
            let f = tx.first[x];
            let mut acc = [1i32 << (RPB - 1); 3];
            for (j, &k) in tx.weights[x].iter().enumerate() {
                let p = canvas(f + j, r);
                acc[0] += p[0] as i32 * k;
                acc[1] += p[1] as i32 * k;
                acc[2] += p[2] as i32 * k;
            }
            let o = (ri * cols + ci) * 3;
            tmp[o] = clip8(acc[0]);
            tmp[o + 1] = clip8(acc[1]);
            tmp[o + 2] = clip8(acc[2]);
        }
    }
    for y in oy0..oy1 {
        let f = ty.first[y];
        for (ci, x) in (ox0..ox1).enumerate() {
            let mut acc = [1i32 << (RPB - 1); 3];
            for (j, &k) in ty.weights[y].iter().enumerate() {
                let o = ((f + j - r0) * cols + ci) * 3;
                acc[0] += tmp[o] as i32 * k;
                acc[1] += tmp[o + 1] as i32 * k;
                acc[2] += tmp[o + 2] as i32 * k;
            }
            let o = ((y - oy0) * ow + x) * 3;
            out[o] = clip8(acc[0]);
            out[o + 1] = clip8(acc[1]);
            out[o + 2] = clip8(acc[2]);
        }
    }
}

// ---------------------------------------------------------------- blur and distance

/// OpenCV's Gaussian kernel for `sigma` with its own size rule for float pictures (`2 * round(4 sigma) + 1`).
pub fn gaussian_kernel(sigma: f64) -> Vec<f32> {
    let n = ((sigma * 4.0 * 2.0 + 1.0).round() as usize) | 1;
    let c = (n as f64 - 1.0) * 0.5;
    let s2 = -0.5 / (sigma * sigma);
    let k: Vec<f64> = (0..n)
        .map(|i| ((i as f64 - c).powi(2) * s2).exp())
        .collect();
    let sum: f64 = k.iter().sum();
    k.iter().map(|v| (v / sum) as f32).collect()
}

/// A separable Gaussian blur of a float plane (`w` x `h`) with OpenCV's default border (reflect 101).
pub fn gaussian_blur(src: &[f32], w: usize, h: usize, sigma: f64) -> Vec<f32> {
    let k = gaussian_kernel(sigma);
    let r = (k.len() / 2) as i64;
    let refl = |i: i64, n: i64| -> usize {
        if n == 1 {
            return 0;
        }
        let mut i = i;
        loop {
            if i < 0 {
                i = -i;
            } else if i >= n {
                i = 2 * n - 2 - i;
            } else {
                return i as usize;
            }
        }
    };
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            let mut a = 0f32;
            for (j, &kv) in k.iter().enumerate() {
                a += row[refl(x as i64 + j as i64 - r, w as i64)] * kv;
            }
            tmp[y * w + x] = a;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for (j, &kv) in k.iter().enumerate() {
            let yy = refl(y as i64 + j as i64 - r, h as i64);
            let (o, s) = (&mut out[y * w..(y + 1) * w], &tmp[yy * w..(yy + 1) * w]);
            for x in 0..w {
                o[x] += s[x] * kv;
            }
        }
    }
    out
}

/// `gaussian_blur` worked out only at the pixels `need` marks (0 elsewhere), with the same sums in the same order, so
/// those pixels are the same to the bit: the horizontal pass is made only on the rows the vertical one reads there.
pub fn gaussian_blur_where(src: &[f32], w: usize, h: usize, sigma: f64, need: &[bool]) -> Vec<f32> {
    let k = gaussian_kernel(sigma);
    let r = (k.len() / 2) as i64;
    let refl = |i: i64, n: i64| -> usize {
        if n == 1 {
            return 0;
        }
        let mut i = i;
        loop {
            if i < 0 {
                i = -i;
            } else if i >= n {
                i = 2 * n - 2 - i;
            } else {
                return i as usize;
            }
        }
    };
    // a needed pixel's vertical taps read rows within r of it (reflected rows stay within that span)
    let mut rows = vec![false; w * h];
    for x in 0..w {
        let mut last = i64::MIN / 2;
        for y in 0..h {
            if need[y * w + x] {
                last = y as i64;
            }
            if y as i64 - last <= r {
                rows[y * w + x] = true;
            }
        }
        let mut next = i64::MAX / 2;
        for y in (0..h).rev() {
            if need[y * w + x] {
                next = y as i64;
            }
            if next - y as i64 <= r {
                rows[y * w + x] = true;
            }
        }
    }
    let mut tmp = vec![0f32; w * h];
    for y in 0..h {
        let row = &src[y * w..(y + 1) * w];
        for x in 0..w {
            if !rows[y * w + x] {
                continue;
            }
            let mut a = 0f32;
            for (j, &kv) in k.iter().enumerate() {
                a += row[refl(x as i64 + j as i64 - r, w as i64)] * kv;
            }
            tmp[y * w + x] = a;
        }
    }
    let mut out = vec![0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            if !need[y * w + x] {
                continue;
            }
            let mut a = 0f32;
            for (j, &kv) in k.iter().enumerate() {
                a += tmp[refl(y as i64 + j as i64 - r, h as i64) * w + x] * kv;
            }
            out[y * w + x] = a;
        }
    }
    out
}

/// Exact Euclidean distance from each `inside` pixel to the nearest outside pixel (0 outside), as
/// `scipy.ndimage.distance_transform_edt` (Felzenszwalb and Huttenlocher's two passes of lower envelopes).
pub fn edt(inside: &[bool], w: usize, h: usize) -> Vec<f32> {
    const INF: f64 = 1e20;
    let mut f = vec![0f64; w * h];
    for i in 0..w * h {
        f[i] = if inside[i] { INF } else { 0.0 };
    }
    let pass = |data: &mut [f64], n: usize, stride: usize, count: usize, step: usize| {
        let mut v = vec![0usize; n];
        let mut z = vec![0f64; n + 1];
        let mut g = vec![0f64; n];
        let mut d = vec![0f64; n];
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
                d[q] = (q as f64 - p as f64).powi(2) + g[p];
            }
            for i in 0..n {
                data[base + i * stride] = d[i];
            }
        }
    };
    pass(&mut f, w, 1, h, w);
    pass(&mut f, h, w, w, 1);
    f.iter()
        .map(|&v| {
            if v >= INF {
                f32::INFINITY
            } else {
                v.sqrt() as f32
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blur_where_matches_the_whole_blur_to_the_bit() {
        let (w, h) = (61, 47);
        let src: Vec<f32> = (0..w * h)
            .map(|i| {
                if ((i % w) as i32 - 30).pow(2) + ((i / w) as i32 - 20).pow(2) < 200 {
                    1.0
                } else {
                    0.0
                }
            })
            .collect();
        let need: Vec<bool> = (0..w * h)
            .map(|i| (i * 7919) % 5 == 0 || i / w == 0 || i / w == h - 1)
            .collect();
        let all = gaussian_blur(&src, w, h, 6.0);
        let some = gaussian_blur_where(&src, w, h, 6.0, &need);
        for i in 0..w * h {
            if need[i] {
                assert_eq!(all[i].to_bits(), some[i].to_bits(), "pixel {i}");
            }
        }
    }

    #[test]
    fn edt_is_exact_on_a_square() {
        let (w, h) = (9, 9);
        let inside: Vec<bool> = (0..w * h)
            .map(|i| (1..8).contains(&(i % w)) && (1..8).contains(&(i / w)))
            .collect();
        let d = edt(&inside, w, h);
        assert_eq!(d[4 * w + 4], 4.0);
        assert_eq!(d[w + 1], 1.0);
        assert_eq!(d[0], 0.0);
        assert!((d[2 * w + 3] - 2.0).abs() < 1e-6);
    }

    #[test]
    fn opaque_over_replaces_and_clear_over_keeps() {
        let mut d = [10, 20, 30, 255];
        over(&mut d, &[1, 2, 3, 0]);
        assert_eq!(d, [10, 20, 30, 255]);
        over(&mut d, &[1, 2, 3, 255]);
        assert_eq!(d, [1, 2, 3, 255]);
    }

    #[test]
    fn half_reduction_keeps_a_flat_colour() {
        let t = Taps::new(40, 20);
        let mut out = vec![0u8; 20 * 20 * 3];
        reduce_rgb(
            &|_, _| [100, 150, 200],
            &t,
            &t,
            &mut out,
            20,
            (0, 20),
            (0, 20),
        );
        assert!(out.chunks(3).all(|p| p == [100, 150, 200]));
    }
}
