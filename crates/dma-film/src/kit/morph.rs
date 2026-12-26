//! Implements 13:14:10q: `scipy.ndimage`'s binary morphology as `dma_studio.kit.measure` uses it, on masks of
//! `bool` in raster order. The default structure is the cross, so `n` iterations of dilation or erosion are a
//! city-block ball of radius `n`, computed exactly by a two-pass city-block distance.

/// A `w` by `h` mask, row after row.
#[derive(Clone, Debug, PartialEq)]
pub struct Mask {
    pub w: usize,
    pub h: usize,
    pub m: Vec<bool>,
}

impl Mask {
    pub fn new(w: usize, h: usize) -> Mask {
        Mask {
            w,
            h,
            m: vec![false; w * h],
        }
    }

    pub fn from_fn(w: usize, h: usize, mut f: impl FnMut(usize, usize) -> bool) -> Mask {
        let mut m = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                m.push(f(x, y));
            }
        }
        Mask { w, h, m }
    }

    #[inline]
    pub fn at(&self, x: usize, y: usize) -> bool {
        self.m[y * self.w + x]
    }

    #[inline]
    pub fn set(&mut self, x: usize, y: usize, v: bool) {
        self.m[y * self.w + x] = v;
    }

    pub fn count(&self) -> usize {
        self.m.iter().filter(|&&v| v).count()
    }

    pub fn any(&self) -> bool {
        self.m.iter().any(|&v| v)
    }

    pub fn and(&self, o: &Mask) -> Mask {
        self.zip(o, |a, b| a && b)
    }

    pub fn or(&self, o: &Mask) -> Mask {
        self.zip(o, |a, b| a || b)
    }

    pub fn and_not(&self, o: &Mask) -> Mask {
        self.zip(o, |a, b| a && !b)
    }

    pub fn not(&self) -> Mask {
        Mask {
            w: self.w,
            h: self.h,
            m: self.m.iter().map(|&v| !v).collect(),
        }
    }

    fn zip(&self, o: &Mask, f: impl Fn(bool, bool) -> bool) -> Mask {
        assert_eq!((self.w, self.h), (o.w, o.h));
        Mask {
            w: self.w,
            h: self.h,
            m: self.m.iter().zip(&o.m).map(|(&a, &b)| f(a, b)).collect(),
        }
    }

    /// Rows `[y0, y1)` and columns `[x0, x1)` set to `v`, clipped to the mask.
    pub fn fill_rect(&mut self, x0: i64, y0: i64, x1: i64, y1: i64, v: bool) {
        let (x0, x1) = (x0.max(0) as usize, (x1.max(0) as usize).min(self.w));
        let (y0, y1) = (y0.max(0) as usize, (y1.max(0) as usize).min(self.h));
        for y in y0..y1.max(y0) {
            for x in x0..x1.max(x0) {
                self.m[y * self.w + x] = v;
            }
        }
    }

    /// Whether any pixel of rows `[y0, y1)`, columns `[x0, x1)` (clipped) is set.
    pub fn any_in(&self, x0: i64, y0: i64, x1: i64, y1: i64) -> bool {
        let (x0, x1) = (x0.max(0) as usize, (x1.max(0) as usize).min(self.w));
        let (y0, y1) = (y0.max(0) as usize, (y1.max(0) as usize).min(self.h));
        (y0..y1.max(y0)).any(|y| (x0..x1.max(x0)).any(|x| self.m[y * self.w + x]))
    }

    /// (x0, y0, x1, y1) of the set pixels, ends exclusive; `None` when empty.
    pub fn bbox(&self) -> Option<(i64, i64, i64, i64)> {
        let mut b: Option<(i64, i64, i64, i64)> = None;
        for y in 0..self.h {
            for x in 0..self.w {
                if self.m[y * self.w + x] {
                    let (x, y) = (x as i64, y as i64);
                    b = Some(match b {
                        None => (x, y, x + 1, y + 1),
                        Some((a, c, d, e)) => (a.min(x), c.min(y), d.max(x + 1), e.max(y + 1)),
                    });
                }
            }
        }
        b
    }

    /// The mask with `p` false pixels around it.
    pub fn padded(&self, p: usize) -> Mask {
        let (w, h) = (self.w + 2 * p, self.h + 2 * p);
        let mut o = Mask::new(w, h);
        for y in 0..self.h {
            o.m[(y + p) * w + p..(y + p) * w + p + self.w]
                .copy_from_slice(&self.m[y * self.w..(y + 1) * self.w]);
        }
        o
    }

    /// The inside of a mask `padded` by `p`.
    pub fn unpadded(&self, p: usize) -> Mask {
        let (w, h) = (self.w - 2 * p, self.h - 2 * p);
        let mut o = Mask::new(w, h);
        for y in 0..h {
            o.m[y * w..(y + 1) * w]
                .copy_from_slice(&self.m[(y + p) * self.w + p..(y + p) * self.w + p + w]);
        }
        o
    }

    /// For each row, whether it has a set pixel.
    pub fn rows_any(&self) -> Vec<bool> {
        (0..self.h)
            .map(|y| self.m[y * self.w..(y + 1) * self.w].iter().any(|&v| v))
            .collect()
    }

    /// For each column, whether it has a set pixel.
    pub fn cols_any(&self) -> Vec<bool> {
        let mut c = vec![false; self.w];
        for y in 0..self.h {
            for x in 0..self.w {
                c[x] |= self.m[y * self.w + x];
            }
        }
        c
    }
}

/// City-block distance from each pixel to the nearest pixel equal to `target`, pixels outside the mask counting
/// as `target` when `outside` (else as never reached); saturates at `u32::MAX / 2`.
fn cityblock(m: &Mask, target: bool, outside: bool) -> Vec<u32> {
    const INF: u32 = u32::MAX / 2;
    let (w, h) = (m.w, m.h);
    let edge = if outside { 1 } else { INF };
    let mut d: Vec<u32> =
        m.m.iter()
            .map(|&v| if v == target { 0 } else { INF })
            .collect();
    for y in 0..h {
        for x in 0..w {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            let up = if y > 0 { d[i - w] + 1 } else { edge };
            let left = if x > 0 { d[i - 1] + 1 } else { edge };
            d[i] = d[i].min(up).min(left);
        }
    }
    for y in (0..h).rev() {
        for x in (0..w).rev() {
            let i = y * w + x;
            if d[i] == 0 {
                continue;
            }
            let down = if y + 1 < h { d[i + w] + 1 } else { edge };
            let right = if x + 1 < w { d[i + 1] + 1 } else { edge };
            d[i] = d[i].min(down).min(right).min(INF);
        }
    }
    d
}

/// `binary_dilation(m, iterations=n)`.
pub fn dilate(m: &Mask, n: u32) -> Mask {
    if n == 0 {
        return m.clone();
    }
    let d = cityblock(m, true, false);
    Mask {
        w: m.w,
        h: m.h,
        m: d.iter().map(|&v| v <= n).collect(),
    }
}

/// `binary_erosion(m, iterations=n)`, the outside being background.
pub fn erode(m: &Mask, n: u32) -> Mask {
    if n == 0 {
        return m.clone();
    }
    let d = cityblock(m, false, true);
    Mask {
        w: m.w,
        h: m.h,
        m: d.iter().map(|&v| v > n).collect(),
    }
}

/// `binary_opening(m, iterations=n)`.
pub fn opening(m: &Mask, n: u32) -> Mask {
    dilate(&erode(m, n), n)
}

/// `binary_closing(m, iterations=n)`.
pub fn closing(m: &Mask, n: u32) -> Mask {
    erode(&dilate(m, n), n)
}

/// `label(m)`: 4-connected components numbered from 1 in the raster order of their first pixel, and their count.
pub fn label(m: &Mask) -> (Vec<u32>, u32) {
    let (w, h) = (m.w, m.h);
    let mut lab = vec![0u32; w * h];
    let mut k = 0u32;
    let mut stack = Vec::new();
    for i in 0..w * h {
        if !m.m[i] || lab[i] != 0 {
            continue;
        }
        k += 1;
        lab[i] = k;
        stack.push(i);
        while let Some(j) = stack.pop() {
            let (x, y) = (j % w, j / w);
            let mut go = |n: usize| {
                if m.m[n] && lab[n] == 0 {
                    lab[n] = k;
                    stack.push(n);
                }
            };
            if x > 0 {
                go(j - 1);
            }
            if x + 1 < w {
                go(j + 1);
            }
            if y > 0 {
                go(j - w);
            }
            if y + 1 < h {
                go(j + w);
            }
        }
    }
    (lab, k)
}

/// `np.bincount(lab.ravel())`, of length `k + 1`.
pub fn bincount(lab: &[u32], k: u32) -> Vec<usize> {
    let mut c = vec![0usize; k as usize + 1];
    for &l in lab {
        c[l as usize] += 1;
    }
    c
}

/// The first index of the largest value, as `np.argmax`.
pub fn argmax<T: PartialOrd + Copy>(v: &[T]) -> usize {
    let mut b = 0;
    for i in 1..v.len() {
        if v[i] > v[b] {
            b = i;
        }
    }
    b
}

/// The pixels whose label is in `keep` (indexed by label).
pub fn select(lab: &[u32], keep: &[bool], w: usize, h: usize) -> Mask {
    Mask {
        w,
        h,
        m: lab.iter().map(|&l| l != 0 && keep[l as usize]).collect(),
    }
}

/// `binary_fill_holes(m)`: background not 4-connected to the edge becomes set.
pub fn fill_holes(m: &Mask) -> Mask {
    let (w, h) = (m.w, m.h);
    let mut reach = vec![false; w * h];
    let mut stack = Vec::new();
    let seed = |i: usize, reach: &mut Vec<bool>, stack: &mut Vec<usize>| {
        if !m.m[i] && !reach[i] {
            reach[i] = true;
            stack.push(i);
        }
    };
    for x in 0..w {
        seed(x, &mut reach, &mut stack);
        seed((h - 1) * w + x, &mut reach, &mut stack);
    }
    for y in 0..h {
        seed(y * w, &mut reach, &mut stack);
        seed(y * w + w - 1, &mut reach, &mut stack);
    }
    while let Some(j) = stack.pop() {
        let (x, y) = (j % w, j / w);
        let mut n = Vec::with_capacity(4);
        if x > 0 {
            n.push(j - 1);
        }
        if x + 1 < w {
            n.push(j + 1);
        }
        if y > 0 {
            n.push(j - w);
        }
        if y + 1 < h {
            n.push(j + w);
        }
        for i in n {
            if !m.m[i] && !reach[i] {
                reach[i] = true;
                stack.push(i);
            }
        }
    }
    Mask {
        w,
        h,
        m: reach.iter().map(|&r| !r).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn brute_dilate(m: &Mask) -> Mask {
        Mask::from_fn(m.w, m.h, |x, y| {
            m.at(x, y)
                || (x > 0 && m.at(x - 1, y))
                || (x + 1 < m.w && m.at(x + 1, y))
                || (y > 0 && m.at(x, y - 1))
                || (y + 1 < m.h && m.at(x, y + 1))
        })
    }

    fn brute_erode(m: &Mask) -> Mask {
        Mask::from_fn(m.w, m.h, |x, y| {
            m.at(x, y)
                && x > 0
                && m.at(x - 1, y)
                && x + 1 < m.w
                && m.at(x + 1, y)
                && y > 0
                && m.at(x, y - 1)
                && y + 1 < m.h
                && m.at(x, y + 1)
        })
    }

    fn noise(w: usize, h: usize, seed: u64) -> Mask {
        let mut s = seed;
        Mask::from_fn(w, h, |_, _| {
            s = s
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (s >> 33).is_multiple_of(3)
        })
    }

    #[test]
    fn iterations_are_repeated_single_steps() {
        let m = noise(37, 23, 7);
        let (mut d, mut e) = (m.clone(), m.clone());
        for n in 1..6 {
            d = brute_dilate(&d);
            e = brute_erode(&e);
            assert_eq!(dilate(&m, n), d, "dilate {n}");
            assert_eq!(erode(&m, n), e, "erode {n}");
        }
    }

    #[test]
    fn labels_follow_raster_order_and_holes_fill() {
        let m = Mask::from_fn(7, 5, |x, y| {
            (x == 5 && y == 0) || (y == 2 && x < 3) || (x == 1 && y >= 2)
        });
        let (lab, k) = label(&m);
        assert_eq!(k, 2);
        assert_eq!(lab[5], 1);
        assert_eq!(lab[2 * 7], 2);
        let ring = Mask::from_fn(5, 5, |x, y| {
            (1..4).contains(&x) && (1..4).contains(&y) && !(x == 2 && y == 2)
        });
        assert!(fill_holes(&ring).at(2, 2));
        assert!(!fill_holes(&ring).at(0, 0));
    }
}
