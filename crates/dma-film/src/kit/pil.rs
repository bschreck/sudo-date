//! Implements 13:14:10r: the part of Pillow 11's `ImageDraw` the kit bake draws with, ported from Pillow's own
//! `Draw.c` and `ImageDraw.py` so the same calls set the same pixels: filled polygons (its scan-line engine), wide
//! lines and their `joint="curve"` pie slices, polygon outlines (a mask keeps a wide outline inside), ellipses filled
//! and outlined (its quarter-by-quarter integer ellipse) and filled pie slices (its clipping tree). Every drawing is
//! a plain overwrite of the ink (no blending), as `ImageDraw.Draw` does on an "L" or "RGBA" picture. Coordinates
//! reach the C code truncated to integers, as Pillow's `_imaging.c` does.

/// A picture of 1 or 4 channels, row after row.
#[derive(Clone, Debug, PartialEq)]
pub struct Canvas {
    pub w: usize,
    pub h: usize,
    pub c: usize,
    pub px: Vec<u8>,
}

pub type Ink = [u8; 4];

impl Canvas {
    pub fn new(w: usize, h: usize, c: usize) -> Canvas {
        Canvas {
            w,
            h,
            c,
            px: vec![0; w * h * c],
        }
    }

    #[inline]
    fn put(&mut self, x: i32, y: i32, ink: Ink) {
        if x >= 0 && y >= 0 && (x as usize) < self.w && (y as usize) < self.h {
            let i = (y as usize * self.w + x as usize) * self.c;
            self.px[i..i + self.c].copy_from_slice(&ink[..self.c]);
        }
    }

    #[inline]
    fn on(&self, x: i32, y: i32) -> bool {
        self.px[(y as usize * self.w + x as usize) * self.c] != 0
    }

    /// `hline8` / `hline32`: `[x0, x1]` on row `y0`, clipped, where `mask` (if any) is set.
    fn hline(&mut self, mut x0: i32, y0: i32, mut x1: i32, ink: Ink, mask: Option<&Canvas>) {
        if y0 < 0 || y0 >= self.h as i32 {
            return;
        }
        if x0 < 0 {
            x0 = 0;
        } else if x0 >= self.w as i32 {
            return;
        }
        if x1 < 0 {
            return;
        } else if x1 >= self.w as i32 {
            x1 = self.w as i32 - 1;
        }
        while x0 <= x1 {
            if mask.is_none_or(|m| m.on(x0, y0)) {
                self.put(x0, y0, ink);
            }
            x0 += 1;
        }
    }

    /// `line8` / `line32`: Pillow's one-pixel line (the last point not drawn).
    fn thin_line(&mut self, mut x0: i32, mut y0: i32, x1: i32, y1: i32, ink: Ink) {
        let (mut dx, mut dy) = (x1 - x0, y1 - y0);
        let xs = if dx < 0 {
            dx = -dx;
            -1
        } else {
            1
        };
        let ys = if dy < 0 {
            dy = -dy;
            -1
        } else {
            1
        };
        if dx == 0 {
            for _ in 0..dy {
                self.put(x0, y0, ink);
                y0 += ys;
            }
        } else if dy == 0 {
            for _ in 0..dx {
                self.put(x0, y0, ink);
                x0 += xs;
            }
        } else if dx > dy {
            let n = dx;
            dy += dy;
            let mut e = dy - dx;
            dx += dx;
            for _ in 0..n {
                self.put(x0, y0, ink);
                if e >= 0 {
                    y0 += ys;
                    e -= dx;
                }
                e += dy;
                x0 += xs;
            }
        } else {
            let n = dy;
            dx += dx;
            let mut e = dx - dy;
            dy += dy;
            for _ in 0..n {
                self.put(x0, y0, ink);
                if e >= 0 {
                    x0 += xs;
                    e -= dy;
                }
                e += dx;
                y0 += ys;
            }
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Edge {
    x0: i32,
    y0: i32,
    xmin: i32,
    ymin: i32,
    xmax: i32,
    ymax: i32,
    dx: f32,
}

fn add_edge(x0: i32, y0: i32, x1: i32, y1: i32) -> Edge {
    let (xmin, xmax) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
    let (ymin, ymax) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
    let dx = if y0 == y1 {
        0.0
    } else {
        (x1 - x0) as f32 / (y1 - y0) as f32
    };
    Edge {
        x0,
        y0,
        xmin,
        ymin,
        xmax,
        ymax,
        dx,
    }
}

/// `ROUND_UP`: half away from zero, in float.
fn round_up(f: f32) -> i32 {
    if f >= 0.0 {
        (f + 0.5).floor() as i32
    } else {
        -((f.abs() + 0.5).floor() as i32)
    }
}

/// `ROUND_DOWN`: half toward zero, in float.
fn round_down(f: f32) -> i32 {
    if f >= 0.0 {
        (f - 0.5).ceil() as i32
    } else {
        -((f.abs() - 0.5).ceil() as i32)
    }
}

#[inline]
fn at(e: &Edge, y: i32) -> f32 {
    (y - e.y0) as f32 * e.dx + e.x0 as f32
}

/// `polygon_generic` without alpha blending (the scan-line fill of `e`).
fn polygon_generic(im: &mut Canvas, e: &[Edge], ink: Ink, mask: Option<&Canvas>) {
    if e.is_empty() {
        return;
    }
    let mut ymin = im.h as i32 - 1;
    let mut ymax = 0;
    let mut table: Vec<&Edge> = Vec::new();
    for ed in e {
        ymin = ymin.min(ed.ymin);
        ymax = ymax.max(ed.ymax);
        if ed.ymin == ed.ymax {
            im.hline(ed.xmin, ed.ymin, ed.xmax, ink, mask);
            continue;
        }
        table.push(ed);
    }
    ymin = ymin.max(0);
    ymax = ymax.min(im.h as i32);
    let mut xx: Vec<f32> = Vec::with_capacity(table.len() * 2);
    let mut y = ymin;
    while y <= ymax {
        xx.clear();
        for i in 0..table.len() {
            let cur = table[i];
            if y >= cur.ymin && y <= cur.ymax {
                xx.push(at(cur, y));
                let j = xx.len();
                if y == cur.ymax && y < ymax {
                    xx.push(xx[j - 1]);
                } else if (y == cur.ymin || y == cur.ymax) && cur.dx != 0.0 {
                    for k in 0..i {
                        let other = table[k];
                        if (y != other.ymin && y != other.ymax) || other.dx == 0.0 {
                            continue;
                        }
                        if xx[j - 1].round() == at(other, y).round() {
                            let offset = if y == cur.ymax { -1 } else { 1 };
                            let adj = at(cur, y + offset);
                            if y + offset >= other.ymin && y + offset <= other.ymax {
                                let adj_o = at(other, y + offset);
                                if xx[j - 1] > adj + 1.0 && xx[j - 1] > adj_o + 1.0 {
                                    xx[j - 1] =
                                        ((adj as f64).max(adj_o as f64) as f32).round() + 1.0;
                                } else if xx[j - 1] < adj - 1.0 && xx[j - 1] < adj_o - 1.0 {
                                    xx[j - 1] =
                                        ((adj as f64).min(adj_o as f64) as f32).round() - 1.0;
                                }
                                break;
                            }
                        }
                    }
                }
            }
        }
        xx.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let mut i = 1;
        while i < xx.len() {
            im.hline(round_up(xx[i - 1]), y, round_down(xx[i]), ink, mask);
            i += 2;
        }
        y += 1;
    }
}

/// `ImagingDrawWideLine`.
fn wide_line(
    im: &mut Canvas,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    ink: Ink,
    width: i32,
    mask: Option<&Canvas>,
) {
    let (dx, dy) = (x1 - x0, y1 - y0);
    if dx == 0 && dy == 0 {
        im.put(x0, y0, ink);
        return;
    }
    let big = (dx as f64).hypot(dy as f64);
    let small = (width - 1) as f64 / 2.0;
    let rd = |f: f64| -> i32 {
        if f >= 0.0 {
            (f - 0.5).ceil() as i32
        } else {
            -((f.abs() - 0.5).ceil() as i32)
        }
    };
    let ru = |f: f64| -> i32 {
        if f >= 0.0 {
            (f + 0.5).floor() as i32
        } else {
            -((f.abs() + 0.5).floor() as i32)
        }
    };
    let ratio_max = ru(small) as f64 / big;
    let ratio_min = rd(small) as f64 / big;
    let dxmin = rd(ratio_min * dy as f64);
    let dxmax = rd(ratio_max * dy as f64);
    let dymin = rd(ratio_min * dx as f64);
    let dymax = rd(ratio_max * dx as f64);
    let v = [
        (x0 - dxmin, y0 + dymax),
        (x1 - dxmin, y1 + dymax),
        (x1 + dxmax, y1 - dymin),
        (x0 + dxmax, y0 - dymin),
    ];
    let e: Vec<Edge> = (0..4)
        .map(|i| add_edge(v[i].0, v[i].1, v[(i + 1) % 4].0, v[(i + 1) % 4].1))
        .collect();
    polygon_generic(im, &e, ink, mask);
}

/// `ImagingDrawPolygon` on integer vertices.
fn polygon_int(
    im: &mut Canvas,
    xy: &[(i32, i32)],
    ink: Ink,
    fill: bool,
    width: i32,
    mask: Option<&Canvas>,
) {
    let count = xy.len();
    if count == 0 {
        return;
    }
    if fill {
        let mut e: Vec<Edge> = Vec::with_capacity(count);
        let mut i = 0;
        while i + 1 < count {
            let (x0, y0) = xy[i];
            let (x1, y1) = xy[i + 1];
            if y0 == y1 && i != 0 && y0 == xy[i - 1].1 {
                let px = xy[i - 1].0;
                if x1 > x0 && x0 > px {
                    e.last_mut().unwrap().xmax = x1;
                    i += 1;
                    continue;
                } else if x1 < x0 && x0 < px {
                    e.last_mut().unwrap().xmin = x1;
                    i += 1;
                    continue;
                }
            }
            e.push(add_edge(x0, y0, x1, y1));
            i += 1;
        }
        if xy[i] != xy[0] {
            e.push(add_edge(xy[i].0, xy[i].1, xy[0].0, xy[0].1));
        }
        polygon_generic(im, &e, ink, mask);
    } else if width == 1 {
        for i in 0..count - 1 {
            im.thin_line(xy[i].0, xy[i].1, xy[i + 1].0, xy[i + 1].1, ink);
        }
        im.thin_line(xy[count - 1].0, xy[count - 1].1, xy[0].0, xy[0].1, ink);
    } else {
        for i in 0..count - 1 {
            wide_line(
                im,
                xy[i].0,
                xy[i].1,
                xy[i + 1].0,
                xy[i + 1].1,
                ink,
                width,
                mask,
            );
        }
        wide_line(
            im,
            xy[count - 1].0,
            xy[count - 1].1,
            xy[0].0,
            xy[0].1,
            ink,
            width,
            mask,
        );
    }
}

// ---------------------------------------------------------------- ellipses

#[derive(Clone, Default)]
struct Quarter {
    cx: i32,
    cy: i32,
    ex: i32,
    ey: i32,
    a2: i64,
    b2: i64,
    a2b2: i64,
    finished: bool,
}

impl Quarter {
    fn new(a: i32, b: i32) -> Quarter {
        if a < 0 || b < 0 {
            return Quarter {
                finished: true,
                ..Default::default()
            };
        }
        let a2 = (a.wrapping_mul(a)) as i64;
        let b2 = (b.wrapping_mul(b)) as i64;
        Quarter {
            cx: a,
            cy: b % 2,
            ex: a % 2,
            ey: b,
            a2,
            b2,
            a2b2: a2 * b2,
            finished: false,
        }
    }

    fn delta(&self, x: i64, y: i64) -> i64 {
        (self.a2 * y * y + self.b2 * x * x - self.a2b2).abs()
    }

    fn next(&mut self) -> Option<(i32, i32)> {
        if self.finished {
            return None;
        }
        let ret = (self.cx, self.cy);
        if self.cx == self.ex && self.cy == self.ey {
            self.finished = true;
        } else {
            let mut nx = self.cx;
            let mut ny = self.cy + 2;
            let mut nd = self.delta(nx as i64, ny as i64);
            if nx > 1 {
                let d = self.delta((self.cx - 2) as i64, (self.cy + 2) as i64);
                if nd > d {
                    nx = self.cx - 2;
                    ny = self.cy + 2;
                    nd = d;
                }
                let d = self.delta((self.cx - 2) as i64, self.cy as i64);
                if nd > d {
                    nx = self.cx - 2;
                    ny = self.cy;
                }
            }
            self.cx = nx;
            self.cy = ny;
        }
        Some(ret)
    }
}

struct EllipseState {
    o: Quarter,
    i: Quarter,
    py: i32,
    pl: i32,
    pr: i32,
    buf: Vec<(i32, i32, i32)>,
    finished: bool,
    leftmost: i32,
}

impl EllipseState {
    fn new(a: i32, b: i32, w: i32) -> EllipseState {
        let mut o = Quarter::new(a, b);
        let leftmost = a % 2;
        let first = if w < 1 { None } else { o.next() };
        match first {
            None => EllipseState {
                o,
                i: Quarter {
                    finished: true,
                    ..Default::default()
                },
                py: 0,
                pl: 0,
                pr: 0,
                buf: Vec::new(),
                finished: true,
                leftmost,
            },
            Some((pr, py)) => EllipseState {
                o,
                i: Quarter::new(a - 2 * (w - 1), b - 2 * (w - 1)),
                py,
                pl: leftmost,
                pr,
                buf: Vec::new(),
                finished: false,
                leftmost,
            },
        }
    }

    /// The next horizontal run (x0, y, x1) on the doubled grid.
    fn next(&mut self) -> Option<(i32, i32, i32)> {
        if self.buf.is_empty() {
            if self.finished {
                return None;
            }
            let y = self.py;
            let mut l = self.pl;
            let r = self.pr;
            let last;
            loop {
                match self.o.next() {
                    Some((_, cy)) if cy <= y => continue,
                    other => {
                        last = other;
                        break;
                    }
                }
            }
            match last {
                None => self.finished = true,
                Some((cx, cy)) => {
                    self.pr = cx;
                    self.py = cy;
                }
            }
            let inner;
            loop {
                match self.i.next() {
                    Some((cx, cy)) if cy <= y => l = cx,
                    other => {
                        inner = other;
                        break;
                    }
                }
            }
            self.pl = match inner {
                None => self.leftmost,
                Some((cx, _)) => cx,
            };
            if (l > 0 || l < r) && y > 0 {
                self.buf.push((if l == 0 { 2 } else { l }, y, r));
            }
            if y > 0 {
                self.buf.push((-r, y, -l));
            }
            if l > 0 || l < r {
                self.buf.push((if l == 0 { 2 } else { l }, -y, r));
            }
            self.buf.push((-r, -y, -l));
        }
        self.buf.pop()
    }
}

/// `ellipseNew` on the integer box `[x0, x1] x [y0, y1]`.
fn ellipse_int(
    im: &mut Canvas,
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    ink: Ink,
    fill: bool,
    width: i32,
) {
    let (a, b) = (x1 - x0, y1 - y0);
    if a < 0 || b < 0 {
        return;
    }
    let w = if fill { a + b } else { width };
    let mut st = EllipseState::new(a, b, w);
    while let Some((xa, y, xb)) = st.next() {
        im.hline(
            x0 + (xa + a) / 2,
            y0 + (y + b) / 2,
            x0 + (xb + a) / 2,
            ink,
            None,
        );
    }
}

// the clipping tree of pie slices
enum Clip {
    And(Box<Clip>, Box<Clip>),
    Or(Box<Clip>, Box<Clip>),
    Half(f64, f64, f64),
}

/// The runs (x0, x1) of `[x0, x1]` on row `y` inside `c`, as (x, type) events.
fn clip(c: Option<&Clip>, x0: i32, y: i32, x1: i32) -> Vec<(i32, i8)> {
    match c {
        None => vec![(x0, 1), (x1, -1)],
        Some(Clip::Half(a, b, cc)) => {
            let eps = 1e-9;
            let (mut x0, mut x1) = (x0, x1);
            let (a, b, cc) = (*a, *b, *cc);
            if a.abs() < eps {
                if b * y as f64 + cc < -eps {
                    x0 = 1;
                    x1 = 0;
                }
            } else {
                let ix = -(b * y as f64 + cc) / a;
                if a * x0 as f64 + b * y as f64 + cc < eps {
                    x0 = (x0 as f64).max(ix).round() as i32;
                }
                if a * x1 as f64 + b * y as f64 + cc < eps {
                    x1 = (x1 as f64).min(ix).round() as i32;
                }
            }
            if x0 <= x1 {
                vec![(x0, 1), (x1, -1)]
            } else {
                Vec::new()
            }
        }
        Some(Clip::And(l, r)) | Some(Clip::Or(l, r)) => {
            let is_or = matches!(c, Some(Clip::Or(..)));
            let l1 = clip(Some(l), x0, y, x1);
            let l2 = clip(Some(r), x0, y, x1);
            let (mut i, mut j) = (0, 0);
            let (mut k1, mut k2) = (0i32, 0i32);
            let mut out: Vec<(i32, i8)> = Vec::new();
            while i < l1.len() || j < l2.len() {
                let t = if j >= l2.len()
                    || (i < l1.len()
                        && (l1[i].0 < l2[j].0 || (l1[i].0 == l2[j].0 && l1[i].1 > l2[j].1)))
                {
                    let t = l1[i];
                    k1 += t.1 as i32;
                    i += 1;
                    t
                } else {
                    let t = l2[j];
                    k2 += t.1 as i32;
                    j += 1;
                    t
                };
                let tail = out.last().map(|e| e.1);
                let keep = if is_or {
                    (t.1 == 1 && tail.is_none_or(|v| v == -1)) || (t.1 == -1 && k1 == 0 && k2 == 0)
                } else {
                    (t.1 == 1 && tail.is_none_or(|v| v == -1) && k1 > 0 && k2 > 0)
                        || (t.1 == -1 && tail == Some(1) && (k1 == 0 || k2 == 0))
                };
                if keep {
                    out.push(t);
                }
            }
            out
        }
    }
}

/// `normalize_angles` (in C float).
fn normalize_angles(al: f32, ar: f32) -> (f32, f32) {
    if ar - al >= 360.0 {
        return (0.0, 360.0);
    }
    let al = ((if al < 0.0 {
        360.0 - ((-al as f64) % 360.0)
    } else {
        al as f64
    }) % 360.0) as f32;
    let ar = (al as f64
        + (if ar < al {
            360.0 - ((al - ar) as f64 % 360.0)
        } else {
            (ar - al) as f64
        }) % 360.0) as f32;
    (al, ar)
}

/// `pieNew` filled (`ImagingDrawPieslice` with fill) on the integer box.
fn pie_fill(im: &mut Canvas, x0: i32, y0: i32, x1: i32, y1: i32, start: f32, end: f32, ink: Ink) {
    let (start, end) = normalize_angles(start, end);
    if start + 360.0 == end {
        ellipse_int(im, x0, y0, x1, y1, ink, true, 0);
        return;
    }
    if start == end {
        return;
    }
    let (a, b) = (x1 - x0, y1 - y0);
    if a < 0 || b < 0 {
        return;
    }
    let w = x1 + y1 - x0 - y0;
    let (al, ar) = (start as f64, end as f64);
    let span = end - start;
    let (xl, xr) = (
        a as f64 * (al * std::f64::consts::PI / 180.0).cos(),
        a as f64 * (ar * std::f64::consts::PI / 180.0).cos(),
    );
    let (yl, yr) = (
        b as f64 * (al * std::f64::consts::PI / 180.0).sin(),
        b as f64 * (ar * std::f64::consts::PI / 180.0).sin(),
    );
    let lc = Box::new(Clip::Half(-yl, xl, 0.0));
    let rc = Box::new(Clip::Half(yr, -xr, 0.0));
    let mut root = if span < 180.0 {
        Clip::And(lc, rc)
    } else {
        Clip::Or(lc, rc)
    };
    if span < 90.0 {
        root = Clip::And(
            Box::new(root),
            Box::new(Clip::Half((xl + xr) / 2.0, (yl + yr) / 2.0, 0.0)),
        );
    }
    let mut st = EllipseState::new(a, b, w);
    while let Some((xa, y, xb)) = st.next() {
        let ev = clip(Some(&root), xa, y, xb);
        let mut k = 0;
        while k + 1 < ev.len() {
            im.hline(
                x0 + (ev[k].0 + a) / 2,
                y0 + (y + b) / 2,
                x0 + (ev[k + 1].0 + a) / 2,
                ink,
                None,
            );
            k += 2;
        }
    }
}

// ---------------------------------------------------------------- ImageDraw

/// `ImageDraw.polygon(xy, fill, outline, width)`.
pub fn polygon(
    im: &mut Canvas,
    xy: &[(f64, f64)],
    fill: Option<Ink>,
    outline: Option<Ink>,
    width: i32,
) {
    let ixy: Vec<(i32, i32)> = xy.iter().map(|&(x, y)| (x as i32, y as i32)).collect();
    if let Some(f) = fill {
        polygon_int(im, &ixy, f, true, 0, None);
    }
    if let Some(o) = outline
        && Some(o) != fill
        && width != 0
    {
        if width == 1 {
            polygon_int(im, &ixy, o, false, 1, None);
        } else {
            let mut mask = Canvas::new(im.w, im.h, 1);
            polygon_int(&mut mask, &ixy, [255; 4], true, 0, None);
            polygon_int(im, &ixy, o, false, width * 2 - 1, Some(&mask));
        }
    }
}

/// `ImageDraw.ellipse(box, fill, outline, width)`.
pub fn ellipse(im: &mut Canvas, b: [f64; 4], fill: Option<Ink>, outline: Option<Ink>, width: i32) {
    let (x0, y0, x1, y1) = (b[0] as i32, b[1] as i32, b[2] as i32, b[3] as i32);
    if let Some(f) = fill {
        ellipse_int(im, x0, y0, x1, y1, f, true, 0);
    }
    if let Some(o) = outline
        && Some(o) != fill
        && width != 0
    {
        ellipse_int(im, x0, y0, x1, y1, o, false, width);
    }
}

/// Python's `%` on floats with a positive divisor.
fn pymod(a: f64, m: f64) -> f64 {
    let r = a % m;
    if r != 0.0 && r < 0.0 { r + m } else { r }
}

/// `ImageDraw.line(xy, fill, width, joint)`.
pub fn line(im: &mut Canvas, xy: &[(f64, f64)], ink: Ink, width: i32, curve: bool) {
    if width <= 1 {
        let mut last = None;
        for i in 0..xy.len().saturating_sub(1) {
            let (a, b) = (xy[i], xy[i + 1]);
            im.thin_line(a.0 as i32, a.1 as i32, b.0 as i32, b.1 as i32, ink);
            last = Some(b);
        }
        if let Some(p) = last {
            im.put(p.0 as i32, p.1 as i32, ink);
        }
    } else {
        for i in 0..xy.len().saturating_sub(1) {
            let (a, b) = (xy[i], xy[i + 1]);
            wide_line(
                im, a.0 as i32, a.1 as i32, b.0 as i32, b.1 as i32, ink, width, None,
            );
        }
    }
    if !(curve && width > 4) {
        return;
    }
    let w = width as f64;
    for i in 1..xy.len().saturating_sub(1) {
        let p = xy[i];
        let ang =
            |s: (f64, f64), e: (f64, f64)| pymod((e.0 - s.0).atan2(s.1 - e.1).to_degrees(), 360.0);
        let a0 = ang(xy[i - 1], p);
        let a1 = ang(p, xy[i + 1]);
        if a0 == a1 {
            continue;
        }
        let coord_at = |c: (f64, f64), angle: f64| {
            let angle = angle - 90.0;
            let d = w / 2.0 - 1.0;
            let f = |v: f64, pd: f64| v + if pd > 0.0 { pd.floor() } else { pd.ceil() };
            (
                f(c.0, d * angle.to_radians().cos()),
                f(c.1, d * angle.to_radians().sin()),
            )
        };
        let flipped = (a1 > a0 && a1 - 180.0 > a0) || (a1 < a0 && a1 + 180.0 > a0);
        let b = [
            p.0 - w / 2.0 + 1.0,
            p.1 - w / 2.0 + 1.0,
            p.0 + w / 2.0 - 1.0,
            p.1 + w / 2.0 - 1.0,
        ];
        let (s, e) = if flipped {
            (a1 + 90.0, a0 + 90.0)
        } else {
            (a0 - 90.0, a1 - 90.0)
        };
        pie_fill(
            im,
            b[0] as i32,
            b[1] as i32,
            b[2] as i32,
            b[3] as i32,
            (s - 90.0) as f32,
            (e - 90.0) as f32,
            ink,
        );
        if width > 8 {
            let gap = if flipped {
                [coord_at(p, a0 + 90.0), p, coord_at(p, a1 + 90.0)]
            } else {
                [coord_at(p, a0 - 90.0), p, coord_at(p, a1 - 90.0)]
            };
            line(im, &gap, ink, 3, false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(c: &Canvas) -> Vec<String> {
        (0..c.h)
            .map(|y| {
                (0..c.w)
                    .map(|x| if c.px[y * c.w + x] != 0 { '#' } else { '.' })
                    .collect()
            })
            .collect()
    }

    #[test]
    fn a_small_filled_ellipse_is_round_and_symmetric() {
        let mut c = Canvas::new(9, 9, 1);
        ellipse(&mut c, [1.0, 1.0, 7.0, 7.0], Some([255; 4]), None, 1);
        let r = rows(&c);
        for y in 0..9 {
            let s: String = r[y].chars().rev().collect();
            assert_eq!(s, r[y], "row {y} is not mirror symmetric: {r:?}");
            assert_eq!(r[y], r[8 - y], "{r:?}");
        }
        assert_eq!(r[4], ".#######.");
        assert_eq!(r[0], ".........");
    }

    #[test]
    fn a_filled_square_covers_its_corners() {
        let mut c = Canvas::new(6, 6, 1);
        polygon(
            &mut c,
            &[(1.0, 1.0), (4.0, 1.0), (4.0, 4.0), (1.0, 4.0)],
            Some([255; 4]),
            None,
            1,
        );
        assert_eq!(
            c.px.iter().filter(|&&v| v != 0).count(),
            16,
            "{:?}",
            rows(&c)
        );
    }

    #[test]
    fn a_wide_line_is_as_wide_as_asked() {
        let mut c = Canvas::new(20, 20, 1);
        line(&mut c, &[(2.0, 10.0), (17.0, 10.0)], [255; 4], 5, false);
        let col: usize = (0..20).filter(|&y| c.px[y * 20 + 9] != 0).count();
        assert_eq!(col, 5, "{:?}", rows(&c));
    }
}
