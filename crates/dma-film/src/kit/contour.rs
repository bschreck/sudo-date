//! Implements 13:14:10q: OpenCV's outlines as `dma_studio.kit.measure` uses them, ported from OpenCV's own code so
//! the same mask gives the same points: `findContours` (external outlines, every point; Suzuki's border following
//! on a mask framed by a zero pixel, last found first), `contourArea`, `approxPolyDP` (closed), `convexHull`
//! (Sklansky, with its cyclic shift of the output) and `fillConvexPoly`.

use super::morph::Mask;

pub type Pt = (i32, i32);

const DELTA: [(i32, i32); 8] = [
    (1, 0),
    (1, -1),
    (0, -1),
    (-1, -1),
    (-1, 0),
    (-1, 1),
    (0, 1),
    (1, 1),
];

/// `cv2.findContours(m, RETR_EXTERNAL, CHAIN_APPROX_NONE)`.
pub fn find_external(m: &Mask) -> Vec<Vec<Pt>> {
    let (w, h) = (m.w as i64 + 2, m.h as i64 + 2);
    let mut img = vec![0i8; (w * h) as usize];
    for y in 0..m.h {
        for x in 0..m.w {
            if m.at(x, y) {
                img[((y as i64 + 1) * w + x as i64 + 1) as usize] = 1;
            }
        }
    }
    let step = w;
    let deltas: Vec<i64> = (0..16)
        .map(|i| DELTA[i % 8].0 as i64 + DELTA[i % 8].1 as i64 * step)
        .collect();
    let mut found: Vec<Vec<Pt>> = Vec::new();
    // the scanner of cvFindNextContour, mode 0 (external)
    let mut lnbd: (i64, i64) = (0, 1);
    for y in 1..h - 1 {
        let row = y * step;
        let mut prev: i8 = 0;
        let mut x = 1i64;
        while x < w - 1 {
            let mut p = img[(row + x) as usize];
            while x < w - 1 && p == prev {
                x += 1;
                if x < w - 1 {
                    p = img[(row + x) as usize];
                }
            }
            if x >= w - 1 {
                break;
            }
            let skip = if !(prev == 0 && p == 1) {
                // not an outer border: a hole's border (which external mode does not follow) or nothing
                if p == 0 && prev >= 1 && (prev as i32) & -2 != 0 {
                    lnbd.0 = x - 1;
                }
                true
            } else {
                img[(lnbd.1 * step + lnbd.0) as usize] > 0
            };
            if !skip {
                let pts = fetch(&mut img, &deltas, row + x, (x as i32 - 1, y as i32 - 1));
                found.push(pts);
                // the scanner resumes after the start pixel, which is now marked
                prev = img[(row + x) as usize];
                x += 1;
                continue;
            }
            prev = p;
            if (prev as i32) & -2 != 0 {
                lnbd.0 = x;
            }
            x += 1;
        }
        lnbd = (0, y + 1);
    }
    found.reverse();
    found
}

/// icvFetchContour for an outer border starting at `i0`, every point kept (method 0), marking the border.
fn fetch(img: &mut [i8], deltas: &[i64], i0: i64, mut pt: Pt) -> Vec<Pt> {
    const NBD: i8 = 2;
    let mut out = Vec::new();
    let mut s: usize = 4;
    let s_end0 = s;
    let mut i1;
    loop {
        s = (s + 7) & 7;
        i1 = i0 + deltas[s];
        if img[i1 as usize] != 0 || s == s_end0 {
            break;
        }
    }
    if s == s_end0 {
        img[i0 as usize] = NBD | -128;
        out.push(pt);
        return out;
    }
    let mut i3 = i0;
    let mut i4;
    loop {
        let s_end = s;
        let mut ss = s.min(15);
        loop {
            ss += 1;
            i4 = i3 + deltas[ss];
            if img[i4 as usize] != 0 || ss >= 15 {
                break;
            }
        }
        s = ss & 7;
        if s >= 1 && s - 1 < s_end {
            img[i3 as usize] = NBD | -128;
        } else if img[i3 as usize] == 1 {
            img[i3 as usize] = NBD;
        }
        out.push(pt);
        pt.0 += DELTA[s].0;
        pt.1 += DELTA[s].1;
        if i4 == i0 && i3 == i1 {
            break;
        }
        i3 = i4;
        s = (s + 4) & 7;
    }
    out
}

/// `cv2.contourArea` (unsigned).
pub fn area(c: &[Pt]) -> f64 {
    if c.len() < 3 {
        return 0.0;
    }
    let mut a = 0f64;
    let mut prev = c[c.len() - 1];
    for &p in c {
        a += prev.0 as f64 * p.1 as f64 - prev.1 as f64 * p.0 as f64;
        prev = p;
    }
    (a * 0.5).abs()
}

/// `cv2.approxPolyDP(c, eps, closed=True)` on integer points.
pub fn approx_poly_dp(src: &[Pt], eps: f64) -> Vec<Pt> {
    let count0 = src.len();
    if count0 == 0 {
        return Vec::new();
    }
    let count = count0;
    let eps = eps * eps;
    let mut dst: Vec<Pt> = Vec::with_capacity(count);
    let mut stack: Vec<(usize, usize)> = Vec::new();
    let mut right_slice: (usize, usize) = (0, 0);
    let mut pos: usize = 0;
    let mut start_pt: Pt = (-1000000, -1000000);
    let mut le_eps = false;
    let read = |pos: &mut usize| {
        let p = src[*pos];
        *pos += 1;
        if *pos >= count {
            *pos = 0;
        }
        p
    };
    // 1. two roughly farthest points
    for _ in 0..3 {
        let mut max_dist = 0f64;
        pos = (pos + right_slice.0) % count;
        start_pt = read(&mut pos);
        for j in 1..count {
            let pt = read(&mut pos);
            let dx = (pt.0 - start_pt.0) as f64;
            let dy = (pt.1 - start_pt.1) as f64;
            let dist = dx * dx + dy * dy;
            if dist > max_dist {
                max_dist = dist;
                right_slice.0 = j;
            }
        }
        le_eps = max_dist <= eps;
    }
    // 2. the stack
    if !le_eps {
        let s0 = pos % count;
        right_slice.1 = s0;
        let s1 = (right_slice.0 + s0) % count;
        right_slice.0 = s1;
        stack.push(right_slice);
        stack.push((s0, s1));
    } else {
        dst.push(start_pt);
    }
    // 3. the recursion
    while let Some(slice) = stack.pop() {
        let end_pt = src[slice.1];
        pos = slice.0;
        start_pt = read(&mut pos);
        if pos != slice.1 {
            let dx = (end_pt.0 - start_pt.0) as f64;
            let dy = (end_pt.1 - start_pt.1) as f64;
            let mut max_dist = 0f64;
            while pos != slice.1 {
                let pt = read(&mut pos);
                let dist =
                    (((pt.1 - start_pt.1) as f64) * dx - ((pt.0 - start_pt.0) as f64) * dy).abs();
                if dist > max_dist {
                    max_dist = dist;
                    right_slice.0 = (pos + count - 1) % count;
                }
            }
            le_eps = max_dist * max_dist <= eps * (dx * dx + dy * dy);
        } else {
            le_eps = true;
            start_pt = src[slice.0];
        }
        if le_eps {
            dst.push(start_pt);
        } else {
            right_slice.1 = slice.1;
            let left = (slice.0, right_slice.0);
            stack.push(right_slice);
            stack.push(left);
        }
    }
    // 4. clean up points on nearly straight lines
    let count = dst.len();
    let mut new_count = count;
    if count == 0 {
        return dst;
    }
    let mut pos = count - 1;
    let rd = |dst: &Vec<Pt>, pos: &mut usize| {
        let p = dst[*pos];
        *pos += 1;
        if *pos >= count {
            *pos = 0;
        }
        p
    };
    let mut start_pt = rd(&dst, &mut pos);
    let mut wpos = pos;
    let mut pt = rd(&dst, &mut pos);
    let mut i = 0usize;
    while i < count && new_count > 2 {
        let end_pt = rd(&dst, &mut pos);
        let dx = (end_pt.0 - start_pt.0) as f64;
        let dy = (end_pt.1 - start_pt.1) as f64;
        let dist = (((pt.0 - start_pt.0) as f64) * dy - ((pt.1 - start_pt.1) as f64) * dx).abs();
        let inner = ((pt.0 - start_pt.0) as f64) * ((end_pt.0 - pt.0) as f64)
            + ((pt.1 - start_pt.1) as f64) * ((end_pt.1 - pt.1) as f64);
        if dist * dist <= 0.5 * eps * (dx * dx + dy * dy) && dx != 0.0 && dy != 0.0 && inner >= 0.0
        {
            new_count -= 1;
            start_pt = end_pt;
            dst[wpos] = start_pt;
            wpos += 1;
            if wpos >= count {
                wpos = 0;
            }
            pt = rd(&dst, &mut pos);
            i += 2;
            continue;
        }
        start_pt = pt;
        dst[wpos] = start_pt;
        wpos += 1;
        if wpos >= count {
            wpos = 0;
        }
        pt = end_pt;
        i += 1;
    }
    dst.truncate(new_count);
    dst
}

fn sign(v: i64) -> i32 {
    (v > 0) as i32 - (v < 0) as i32
}

fn sklansky(
    a: &[Pt],
    start: usize,
    end: usize,
    stack: &mut [usize],
    nsign: i32,
    sign2: i32,
) -> usize {
    let incr: isize = if end > start { 1 } else { -1 };
    let (start, end) = (start as isize, end as isize);
    let mut pprev = start;
    let mut pcur = pprev + incr;
    let mut pnext = pcur + incr;
    let mut stacksize: usize = 3;
    if start == end || a[start as usize] == a[end as usize] {
        stack[0] = start as usize;
        return 1;
    }
    stack[0] = pprev as usize;
    stack[1] = pcur as usize;
    stack[2] = pnext as usize;
    let end = end + incr;
    while pnext != end {
        let cury = a[pcur as usize].1 as i64;
        let nexty = a[pnext as usize].1 as i64;
        let by = nexty - cury;
        if sign(by) != nsign {
            let ax = (a[pcur as usize].0 - a[pprev as usize].0) as i64;
            let bx = (a[pnext as usize].0 - a[pcur as usize].0) as i64;
            let ay = cury - a[pprev as usize].1 as i64;
            let convexity = ay * bx - ax * by;
            if sign(convexity) == sign2 && (ax != 0 || ay != 0) {
                pprev = pcur;
                pcur = pnext;
                pnext += incr;
                stack[stacksize] = pnext as usize;
                stacksize += 1;
            } else if pprev == start {
                pcur = pnext;
                stack[1] = pcur as usize;
                pnext += incr;
                stack[2] = pnext as usize;
            } else {
                stack[stacksize - 2] = pnext as usize;
                pcur = pprev;
                pprev = stack[stacksize - 4] as isize;
                stacksize -= 1;
            }
        } else {
            pnext += incr;
            stack[stacksize - 1] = pnext as usize;
        }
    }
    stacksize - 1
}

/// `cv2.convexHull(points)` (counter-clockwise in OpenCV's sense, points returned).
pub fn convex_hull(data: &[Pt]) -> Vec<Pt> {
    let total = data.len();
    if total == 0 {
        return Vec::new();
    }
    // sorted by x then y; equal points keep no particular order in OpenCV, here their input order
    let mut order: Vec<usize> = (0..total).collect();
    order.sort_by(|&i, &j| data[i].cmp(&data[j]));
    let sorted: Vec<Pt> = order.iter().map(|&i| data[i]).collect();
    let (mut miny, mut maxy) = (0usize, 0usize);
    for i in 1..total {
        let y = sorted[i].1;
        if sorted[miny].1 > y {
            miny = i;
        }
        if sorted[maxy].1 < y {
            maxy = i;
        }
    }
    let mut hull: Vec<usize> = Vec::new();
    let mut stack = vec![0usize; total + 2];
    if sorted[0] == sorted[total - 1] {
        hull.push(0);
    } else {
        let tl_count = sklansky(&sorted, 0, maxy, &mut stack, -1, 1);
        let tl: Vec<usize> = stack[..tl_count].to_vec();
        let tr_count = sklansky(&sorted, total - 1, maxy, &mut stack[tl_count..], -1, -1);
        let tr: Vec<usize> = stack[tl_count..tl_count + tr_count].to_vec();
        // not clockwise: the two upper chains swap
        let (tl, tr) = (tr, tl);
        for i in 0..tl.len().saturating_sub(1) {
            hull.push(order[tl[i]]);
        }
        for i in (1..tr.len()).rev() {
            hull.push(order[tr[i]]);
        }
        let stop_idx: Option<usize> = if tr.len() > 2 {
            Some(tr[1])
        } else if tl.len() > 2 {
            Some(tl[tl.len() - 2])
        } else {
            None
        };
        let bl_count = sklansky(&sorted, 0, miny, &mut stack, 1, -1);
        let mut bl: Vec<usize> = stack[..bl_count].to_vec();
        let br_count = sklansky(&sorted, total - 1, miny, &mut stack[bl_count..], 1, 1);
        let mut br: Vec<usize> = stack[bl_count..bl_count + br_count].to_vec();
        if let Some(stop) = stop_idx {
            let check: Option<usize> = if bl.len() > 2 {
                Some(bl[1])
            } else if bl.len() + br.len() > 2 {
                Some(br[2 - bl.len()])
            } else {
                None
            };
            if let Some(c) = check
                && (c == stop || sorted[c] == sorted[stop])
            {
                bl.truncate(2);
                br.truncate(2);
            }
        }
        for i in 0..bl.len().saturating_sub(1) {
            hull.push(order[bl[i]]);
        }
        for i in (1..br.len()).rev() {
            hull.push(order[br[i]]);
        }
        // the cyclic shift that makes the indices ascend or descend, where it can
        let nout = hull.len();
        if nout >= 3 {
            let (mut min_idx, mut max_idx, mut lt) = (0usize, 0usize, 0usize);
            let mut i = 1;
            while i < nout {
                let idx = hull[i];
                lt += (hull[i - 1] < idx) as usize;
                if lt > 1 && lt + 2 <= i {
                    break;
                }
                if idx < hull[min_idx] {
                    min_idx = i;
                }
                if idx > hull[max_idx] {
                    max_idx = i;
                }
                i += 1;
            }
            let mmdist = (max_idx as isize - min_idx as isize).unsigned_abs();
            if (mmdist == 1 || mmdist == nout - 1) && (lt <= 1 || lt + 2 >= nout) {
                let ascending = (max_idx + 1) % nout == min_idx;
                let i0 = if ascending { min_idx } else { max_idx };
                let mut j = i0;
                if i0 > 0 {
                    let mut shifted = vec![0usize; nout];
                    let mut i = 0;
                    while i < nout {
                        let curr = hull[j];
                        shifted[i] = curr;
                        let next_j = if j + 1 < nout { j + 1 } else { 0 };
                        let next = hull[next_j];
                        if i < nout - 1 && (ascending != (curr < next)) {
                            break;
                        }
                        j = next_j;
                        i += 1;
                    }
                    if i == nout {
                        hull = shifted;
                    }
                }
            }
        }
    }
    hull.iter().map(|&i| data[i]).collect()
}

/// `cv2.fillConvexPoly(mask, poly, 1)` (8-connected, no sub-pixel shift), ported from OpenCV 5's `drawing.cpp`.
pub fn fill_convex(w: usize, h: usize, v: &[Pt]) -> Mask {
    const XY_SHIFT: i64 = 16;
    const XY_ONE: i64 = 1 << XY_SHIFT;
    let mut m = Mask::new(w, h);
    let npts = v.len();
    if npts == 0 {
        return m;
    }
    let (delta1, delta2) = (XY_ONE >> 1, XY_ONE >> 1);
    let mut p0 = v[npts - 1];
    let (mut xmin, mut xmax, mut ymin, mut ymax) =
        (v[0].0 as i64, v[0].0 as i64, v[0].1 as i64, v[0].1 as i64);
    let mut imin = 0usize;
    for (i, &p) in v.iter().enumerate() {
        if (p.1 as i64) < ymin {
            ymin = p.1 as i64;
            imin = i;
        }
        ymax = ymax.max(p.1 as i64);
        xmax = xmax.max(p.0 as i64);
        xmin = xmin.min(p.0 as i64);
        cv_line(&mut m, p0, p);
        p0 = p;
    }
    if npts < 3 || xmax < 0 || ymax < 0 || xmin >= w as i64 || ymin >= h as i64 {
        return m;
    }
    let ymax = ymax.min(h as i64 - 1);
    // (idx, di, x, dx, ye) of the left and right edges
    let mut edge = [
        (imin, 1usize, -XY_ONE, 0i64, ymin),
        (imin, npts - 1, -XY_ONE, 0i64, ymin),
    ];
    let mut edges = npts as i64;
    let mut y = ymin;
    loop {
        for e in edge.iter_mut() {
            if y >= e.4 {
                let (mut idx0, di) = (e.0, e.1);
                let mut idx = idx0 + di;
                if idx >= npts {
                    idx -= npts;
                }
                loop {
                    let go = edges > 0;
                    edges -= 1;
                    if !go {
                        break;
                    }
                    let ty = v[idx].1 as i64;
                    if ty > y {
                        let xs = (v[idx0].0 as i64) << XY_SHIFT;
                        let xe = (v[idx].0 as i64) << XY_SHIFT;
                        e.4 = ty;
                        e.3 = ((xe - xs) * 2 + (ty - y)) / (2 * (ty - y));
                        e.2 = xs;
                        e.0 = idx;
                        break;
                    }
                    idx0 = idx;
                    idx += di;
                    if idx >= npts {
                        idx -= npts;
                    }
                }
            }
        }
        if edges < 0 {
            break;
        }
        if y >= 0 {
            let (l, r) = if edge[0].2 > edge[1].2 {
                (1, 0)
            } else {
                (0, 1)
            };
            let mut xx1 = ((edge[l].2 + delta1) >> XY_SHIFT) as i32;
            let mut xx2 = ((edge[r].2 + delta2) >> XY_SHIFT) as i32;
            if xx2 >= 0 && xx1 < w as i32 {
                xx1 = xx1.max(0);
                xx2 = xx2.min(w as i32 - 1);
                for x in xx1..=xx2 {
                    m.set(x as usize, y as usize, true);
                }
            }
        }
        edge[0].2 += edge[0].3;
        edge[1].2 += edge[1].3;
        y += 1;
        if y > ymax {
            break;
        }
    }
    m
}

/// OpenCV's `clipLine` to a `w` by `h` picture; false when the line misses it.
fn clip_line(w: i64, h: i64, p1: &mut (i64, i64), p2: &mut (i64, i64)) -> bool {
    let (right, bottom) = (w - 1, h - 1);
    let code = |p: (i64, i64)| {
        (p.0 < 0) as i32
            + (p.0 > right) as i32 * 2
            + (p.1 < 0) as i32 * 4
            + (p.1 > bottom) as i32 * 8
    };
    let (mut c1, mut c2) = (code(*p1), code(*p2));
    if (c1 & c2) == 0 && (c1 | c2) != 0 {
        if c1 & 12 != 0 {
            let a = if c1 < 8 { 0 } else { bottom };
            p1.0 += ((a - p1.1) as f64 * (p2.0 - p1.0) as f64 / (p2.1 - p1.1) as f64) as i64;
            p1.1 = a;
            c1 = (p1.0 < 0) as i32 + (p1.0 > right) as i32 * 2;
        }
        if c2 & 12 != 0 {
            let a = if c2 < 8 { 0 } else { bottom };
            p2.0 += ((a - p2.1) as f64 * (p2.0 - p1.0) as f64 / (p2.1 - p1.1) as f64) as i64;
            p2.1 = a;
            c2 = (p2.0 < 0) as i32 + (p2.0 > right) as i32 * 2;
        }
        if (c1 & c2) == 0 && (c1 | c2) != 0 {
            if c1 != 0 {
                let a = if c1 == 1 { 0 } else { right };
                p1.1 += ((a - p1.0) as f64 * (p2.1 - p1.1) as f64 / (p2.0 - p1.0) as f64) as i64;
                p1.0 = a;
                c1 = 0;
            }
            if c2 != 0 {
                let a = if c2 == 1 { 0 } else { right };
                p2.1 += ((a - p2.0) as f64 * (p2.1 - p1.1) as f64 / (p2.0 - p1.0) as f64) as i64;
                p2.0 = a;
                c2 = 0;
            }
        }
    }
    (c1 | c2) == 0
}

/// OpenCV's 8-connected `Line` (a `LineIterator` drawn left to right).
fn cv_line(m: &mut Mask, a: Pt, b: Pt) {
    let (w, h) = (m.w as i64, m.h as i64);
    let (mut p1, mut p2) = ((a.0 as i64, a.1 as i64), (b.0 as i64, b.1 as i64));
    let out = |p: (i64, i64)| p.0 < 0 || p.0 >= w || p.1 < 0 || p.1 >= h;
    if (out(p1) || out(p2)) && !clip_line(w, h, &mut p1, &mut p2) {
        return;
    }
    let (mut dx, mut dy) = (p2.0 - p1.0, p2.1 - p1.1);
    let (mut sx, mut sy) = (1i64, 1i64);
    if dx < 0 {
        dx = -dx;
        dy = -dy;
        p1 = p2;
    }
    if dy < 0 {
        dy = -dy;
        sy = -1;
    }
    let vert = dy > dx;
    if vert {
        std::mem::swap(&mut dx, &mut dy);
        std::mem::swap(&mut sx, &mut sy);
    }
    let mut err = dx - (dy + dy);
    let plus_delta = dx + dx;
    let minus_delta = -(dy + dy);
    // the major step always, the minor one when err < 0
    let (major, minor) = if vert {
        ((0, sx), (sy, 0))
    } else {
        ((sx, 0), (0, sy))
    };
    let mut p = p1;
    for _ in 0..dx + 1 {
        m.set(p.0 as usize, p.1 as usize, true);
        let neg = err < 0;
        err += minus_delta + if neg { plus_delta } else { 0 };
        p.0 += major.0 + if neg { minor.0 } else { 0 };
        p.1 += major.1 + if neg { minor.1 } else { 0 };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_square_outline_starts_top_left_and_runs_down_first() {
        let m = Mask::from_fn(6, 6, |x, y| (1..4).contains(&x) && (2..5).contains(&y));
        let cs = find_external(&m);
        assert_eq!(cs.len(), 1);
        let c = &cs[0];
        assert_eq!(c[0], (1, 2));
        assert_eq!(c[1], (1, 3)); // OpenCV follows an outer border counter-clockwise on screen: down the left side
        assert_eq!(c.len(), 8);
        assert_eq!(area(c), 4.0);
        let mut a = approx_poly_dp(c, 0.5);
        a.sort();
        assert_eq!(a, vec![(1, 2), (1, 4), (3, 2), (3, 4)]);
    }

    #[test]
    fn single_pixels_and_order() {
        let m = Mask::from_fn(5, 5, |x, y| (x, y) == (1, 1) || (x, y) == (3, 3));
        let cs = find_external(&m);
        assert_eq!(cs, vec![vec![(3, 3)], vec![(1, 1)]]);
    }

    #[test]
    fn hull_of_a_square_with_inner_points() {
        let pts: Vec<Pt> = (0..5).flat_map(|y| (0..5).map(move |x| (x, y))).collect();
        let h = convex_hull(&pts);
        assert_eq!(h.len(), 4);
        for c in [(0, 0), (4, 0), (4, 4), (0, 4)] {
            assert!(h.contains(&c));
        }
        let f = fill_convex(6, 6, &h);
        assert_eq!(f.count(), 25);
        let tri = fill_convex(8, 8, &[(1, 1), (6, 1), (1, 6)]);
        assert!(tri.at(1, 1) && tri.at(6, 1) && tri.at(1, 6) && tri.at(3, 3) && !tri.at(5, 5));
    }
}
