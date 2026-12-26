// Implements 13:14:1f, 13:14:2, 13:14:3b, 13:14:3i, 13:14:8f, 13:14:10j: `draw::Gpu`'s compute passes. Each pass is one
// step of `draw::Cpu` (draw.rs) done for every pixel at once, with the same arithmetic where the GPU allows it:
// Pillow's integer `alpha_composite`, its 22-bit Lanczos reduction, OpenCV's float32 bilinear weights rounded half
// to even, the rim's band from an exact Euclidean distance (exact below 15 px, all the band reads) and its
// float32 Gaussian blur. Pixels are packed RGBA in a u32 (r in the low byte); float planes are stored as their bits.

const CW: i32 = 2560;
const CH: i32 = 1440;
const W: i32 = 1280;
const H: i32 = 720;
const BIG: i32 = 65536;
const TAPS: u32 = 16u;
const RIM_MARGIN: i32 = 32;
const REACH: i32 = 15; // the distance search: exact below it, and the band is 0 from 14 on
const BODY_RIM: f32 = 0.32;
const FRONT_RIM: f32 = 0.22;

struct Eye {
    bx: vec4<i32>,     // the eye's box, drawing px (empty: no eye)
    hull: vec4<i32>,   // its clip, eye px
    pm: vec4<i32>,     // the pupil's mask, its own px
    hm: vec4<i32>,     // the highlight's mask
    pbhb: vec4<i32>,   // where the pupil's and the highlight's masks start, eye px
    off: vec4<u32>,    // art offsets: clip, pupil, highlight, lid
    lid: vec4<i32>,    // a lid shown, and its width
};

struct Brow {
    r: vec4<i32>,      // the brow where it is lifted to, drawing px
    off: vec4<u32>,    // art offset; 1 if there is a brow
};

struct Fig {
    hd: vec4<i32>,     // the face's box, drawing px
    hl: vec4<i32>,     // the turned head, drawing px (empty: none)
    pl: vec4<i32>,     // the placed body, canvas px
    op: vec4<i32>,     // the placed over-head layer (empty: none)
    body: vec4<i32>,   // the pose's body cell, drawing px
    ovc: vec4<i32>,    // the pose's over-head cell, drawing px
    lap: vec4<i32>,    // the tucked lap, canvas px
    front: vec4<i32>,  // the front layer, canvas px
    shadow: vec4<i32>, // the front's table shadow, canvas px
    rb: vec4<i32>,     // a bound of the rim's box, canvas px
    lapv: vec4<i32>,   // the lap's visible box
    frontv: vec4<i32>, // the front's visible box
    field: vec4<i32>,  // x0, x1, width
    w0: vec4<u32>,     // work offsets: face, turned head, placed body, placed over
    w1: vec4<u32>,     // work offsets: alpha, column distance, band, horizontal blur
    w2: vec4<u32>,     // work offsets: blurred alpha; atomics base
    a0: vec4<u32>,     // art offsets: body, over, lap, front
    a1: vec4<u32>,     // art offsets: shadow, field g, field b
    inv0: vec4<f32>,   // the head turn's inverse, first row
    inv1: vec4<f32>,   // second row
    bend: vec4<f32>,   // kax, kay, lnx, lny
    xf: vec4<f32>,     // tx, ty, s, 1 / s
};

// a seat's face this frame, apart from `Fig` so the passes that copy a `Fig` copy no more than they read
struct Face {
    head: vec4<i32>,   // the head cell, drawing px
    mouth: vec4<i32>,  // the mouth shown
    foff: vec4<u32>,   // art offsets: head, mouth
    eye: array<Eye, 2>,
    brow: array<Brow, 2>,
};

struct Params {
    f: array<Fig, 2>,
    face: array<Face, 2>,
    comp: vec4<i32>,  // the canvas box composed this frame
    red: vec4<i32>,   // the output box reduced this frame
    rows: vec4<i32>,  // r0, r1: canvas rows the horizontal pass makes; the Gaussian kernel's length
    light: vec4<f32>, // the rim light's point, canvas px
    rim: vec4<f32>,   // its colour
    s0: vec4<u32>,    // scene offsets: plate, base, small, table
    s1: vec4<u32>,    // candle, under_k, x taps, x weights
    s2: vec4<u32>,    // y taps, y weights, Gaussian kernel, alpha to float
    g: vec4<u32>,     // work offsets: composed canvas, horizontal pass, output, packed RGB
};

@group(0) @binding(0) var<uniform> P: Params;
@group(0) @binding(1) var<storage, read> SC: array<u32>;
@group(0) @binding(2) var<storage, read> A0: array<u32>;
@group(0) @binding(3) var<storage, read> A1: array<u32>;
@group(0) @binding(4) var<storage, read_write> WK: array<u32>;
@group(0) @binding(5) var<storage, read_write> AT: array<atomic<i32>>;

fn art(f: u32, i: u32) -> u32 {
    if (f == 0u) {
        return A0[i];
    }
    return A1[i];
}

fn up(p: u32) -> vec4<u32> {
    return vec4<u32>(p & 255u, (p >> 8u) & 255u, (p >> 16u) & 255u, p >> 24u);
}

fn pk(c: vec4<u32>) -> u32 {
    return c.x | (c.y << 8u) | (c.z << 16u) | (c.w << 24u);
}

fn inr(r: vec4<i32>, x: i32, y: i32) -> bool {
    return x >= r.x && x < r.z && y >= r.y && y < r.w;
}

fn rw(r: vec4<i32>) -> i32 {
    return r.z - r.x;
}

fn rh(r: vec4<i32>) -> i32 {
    return r.w - r.y;
}

fn empty(r: vec4<i32>) -> bool {
    return r.x >= r.z || r.y >= r.w;
}

fn ix(r: vec4<i32>, x: i32, y: i32) -> u32 {
    return u32((y - r.y) * rw(r) + (x - r.x));
}

fn cell_a(f: u32, off: u32, r: vec4<i32>, x: i32, y: i32) -> vec4<u32> {
    if (!inr(r, x, y)) {
        return vec4<u32>(0u);
    }
    return up(art(f, off + ix(r, x, y)));
}

fn cell_w(off: u32, r: vec4<i32>, x: i32, y: i32) -> vec4<u32> {
    if (!inr(r, x, y)) {
        return vec4<u32>(0u);
    }
    return up(WK[off + ix(r, x, y)]);
}

fn fl(i: u32) -> f32 {
    return bitcast<f32>(i);
}

// a / b rounded as IEEE division is (the CPU's), which a GPU's own division need not be: the quotient through the
// reciprocal, then one correction from its remainder
fn dv(a: f32, b: f32, inv_b: f32) -> f32 {
    let q = a * inv_b;
    let r = fma(-q, b, a);
    return fma(r, inv_b, q);
}

// ---------------------------------------------------------------- Pillow's alpha_composite

fn sdiv(a: vec4<u32>) -> vec4<u32> {
    return ((a >> vec4<u32>(8u)) + a) >> vec4<u32>(8u);
}

fn over(d: vec4<u32>, s: vec4<u32>) -> vec4<u32> {
    let sa = s.w;
    if (sa == 0u) {
        return d;
    }
    if (sa == 255u) {
        return vec4<u32>(s.xyz, 255u);
    }
    let outa = sa * 255u + d.w * (255u - sa);
    let c1 = sa * 255u * 255u * 128u / outa;
    let c2 = 255u * 128u - c1;
    let t = vec4<u32>(s.xyz * c1 + d.xyz * c2 + vec3<u32>(0x80u << 7u), outa + 0x80u);
    let q = sdiv(t);
    return vec4<u32>(q.xyz >> vec3<u32>(7u), q.w);
}

// ---------------------------------------------------------------- OpenCV's bilinear sample

fn bil(p00: vec4<u32>, p01: vec4<u32>, p10: vec4<u32>, p11: vec4<u32>, fx: f32, fy: f32) -> vec4<u32> {
    if (all((p00 | p01 | p10 | p11) == vec4<u32>(0u))) {
        return vec4<u32>(0u);
    }
    let w00 = (1.0 - fx) * (1.0 - fy);
    let w01 = fx * (1.0 - fy);
    let w10 = (1.0 - fx) * fy;
    let w11 = fx * fy;
    let v = vec4<f32>(p00) * w00 + vec4<f32>(p01) * w01 + vec4<f32>(p10) * w10 + vec4<f32>(p11) * w11;
    return vec4<u32>(clamp(round(v), vec4<f32>(0.0), vec4<f32>(255.0)));
}

// ---------------------------------------------------------------- the face (`take3.draw_face`) and its turn

const INK: vec3<u32> = vec3<u32>(40u, 39u, 40u);

fn mask(f: u32, off: u32, r: vec4<i32>, x: i32, y: i32) -> bool {
    return inr(r, x, y) && art(f, off + ix(r, x, y)) != 0u;
}

// one eye's pixel over `c` (drawing px), read straight from the uniform (a copied struct would be private memory)
fn eye_px(f: u32, e: u32, x: i32, y: i32, c: vec4<u32>) -> vec4<u32> {
    let bx = P.face[f].eye[e].bx;
    if (empty(bx) || !inr(bx, x, y)) {
        return c;
    }
    let off = P.face[f].eye[e].off;
    let pbhb = P.face[f].eye[e].pbhb;
    let xi = x - bx.x;
    let yi = y - bx.y;
    var hit = false;
    var col = vec3<u32>(0u);
    if (mask(f, off.x, P.face[f].eye[e].hull, xi, yi)) {
        if (mask(f, off.z, P.face[f].eye[e].hm, xi - pbhb.z, yi - pbhb.w)) {
            hit = true;
            col = vec3<u32>(255u);
        } else if (mask(f, off.y, P.face[f].eye[e].pm, xi - pbhb.x, yi - pbhb.y)) {
            hit = true;
            col = INK;
        }
    }
    let lid = P.face[f].eye[e].lid;
    if (lid.x != 0) {
        let p = up(art(f, off.w + u32(yi * lid.y + xi)));
        if (p.w != 0u) {
            hit = true;
            col = p.xyz;
        }
    }
    if (hit) {
        return vec4<u32>(col, 255u);
    }
    return c;
}

fn brow_px(f: u32, b: u32, x: i32, y: i32, c: vec4<u32>) -> vec4<u32> {
    let r = P.face[f].brow[b].r;
    let off = P.face[f].brow[b].off;
    if (off.y == 0u || !inr(r, x, y)) {
        return c;
    }
    return over(c, cell_a(f, off.x, r, x, y));
}

// one pixel of this frame's face (drawing px): the head, each eye's pupil and highlight in its clip under its lid,
// the brows lifted, the mouth
fn tap_face(f: u32, x: i32, y: i32) -> vec4<u32> {
    if (!inr(P.f[f].hd, x, y)) {
        return vec4<u32>(0u);
    }
    var c = cell_a(f, P.face[f].foff.x, P.face[f].head, x, y);
    c = eye_px(f, 0u, x, y, c);
    c = eye_px(f, 1u, x, y, c);
    c = brow_px(f, 0u, x, y, c);
    c = brow_px(f, 1u, x, y, c);
    let mr = P.face[f].mouth;
    if (inr(mr, x, y)) {
        let s = cell_a(f, P.face[f].foff.y, mr, x, y);
        if (s.w != 0u) {
            c = s;
        }
    }
    return c;
}

// the face drawn once a pixel into the work buffer, for the turn's four taps a pixel to read
@compute @workgroup_size(16, 16, 1)
fn face(@builtin(global_invocation_id) id: vec3<u32>) {
    let f = id.z;
    let r = P.f[f].hd;
    let lx = i32(id.x);
    let ly = i32(id.y);
    if (empty(r) || lx >= rw(r) || ly >= rh(r)) {
        return;
    }
    WK[P.f[f].w0.x + u32(ly * rw(r) + lx)] = pk(tap_face(f, r.x + lx, r.y + ly));
}

@compute @workgroup_size(16, 16, 1)
fn warp(@builtin(global_invocation_id) id: vec3<u32>) {
    let F = P.f[id.z];
    let r = F.hl;
    let lx = i32(id.x);
    let ly = i32(id.y);
    if (empty(r) || lx >= rw(r) || ly >= rh(r)) {
        return;
    }
    let x = f32(r.x + lx);
    let y = f32(r.y + ly);
    let sx = F.inv0.x * x + F.inv0.y * y + F.inv0.z;
    let sy = F.inv1.x * x + F.inv1.y * y + F.inv1.z;
    let fx0 = floor(sx);
    let fy0 = floor(sy);
    let i = i32(fx0);
    let j = i32(fy0);
    let o = F.w0.x;
    let p = bil(cell_w(o, F.hd, i, j), cell_w(o, F.hd, i + 1, j), cell_w(o, F.hd, i, j + 1),
                cell_w(o, F.hd, i + 1, j + 1), sx - fx0, sy - fy0);
    WK[F.w0.y + ix(r, r.x + lx, r.y + ly)] = pk(p);
}

// ---------------------------------------------------------------- the figure bent and placed (`render.place`)

var<workgroup> wv: array<atomic<i32>, 4>;
var<workgroup> wb: array<atomic<i32>, 16>;

fn tap_body(f: u32, F: Fig, x: i32, y: i32) -> vec4<u32> {
    var d = cell_a(f, F.a0.x, F.body, x, y);
    if (inr(F.hl, x, y)) {
        d = over(d, cell_w(F.w0.y, F.hl, x, y));
    }
    return d;
}

fn tap_over(f: u32, F: Fig, x: i32, y: i32) -> vec4<u32> {
    return cell_a(f, F.a0.y, F.ovc, x, y);
}

// the source point a canvas pixel of the figure is read from
fn bent(f: u32, F: Fig, x: i32, y: i32) -> vec2<f32> {
    let fi = u32(y * F.field.z + (x - F.field.x));
    let g = fl(art(f, F.a1.y + fi));
    let b = fl(art(f, F.a1.z + fi));
    let yv = dv(f32(y) - F.xf.y, F.xf.z, F.xf.w);
    let mx = (dv(f32(x) - F.xf.x, F.xf.z, F.xf.w) - F.bend.x * g) - F.bend.z * b;
    let my = (yv - F.bend.y * g) - F.bend.w * b;
    return vec2<f32>(mx, my);
}

fn place_px(which: u32, f: u32, F: Fig, x: i32, y: i32) -> vec4<u32> {
    let m = bent(f, F, x, y);
    let m0 = floor(m);
    let i = i32(m0.x);
    let j = i32(m0.y);
    let fr = m - m0;
    if (which == 0u) {
        return bil(tap_body(f, F, i, j), tap_body(f, F, i + 1, j), tap_body(f, F, i, j + 1),
                   tap_body(f, F, i + 1, j + 1), fr.x, fr.y);
    }
    return bil(tap_over(f, F, i, j), tap_over(f, F, i + 1, j), tap_over(f, F, i, j + 1),
               tap_over(f, F, i + 1, j + 1), fr.x, fr.y);
}

fn place_pass(which: u32, id: vec3<u32>, lid: vec3<u32>, wid: vec3<u32>) {
    let f = id.z;
    let F = P.f[f];
    var r = F.pl;
    var off = F.w0.z;
    var vis = F.w2.y;
    if (which == 1u) {
        r = F.op;
        off = F.w0.w;
        vis = F.w2.y + 4u;
    }
    let li = lid.x + lid.y * 16u;
    if (li < 4u) {
        atomicStore(&wv[li], 0);
    }
    if (li < 16u) {
        atomicStore(&wb[li], 0);
    }
    workgroupBarrier();
    let lx = i32(id.x);
    let ly = i32(id.y);
    let x = r.x + lx;
    let y = r.y + ly;
    var a = 0u;
    if (!empty(r) && lx < rw(r) && ly < rh(r)) {
        let p = place_px(which, f, F, x, y);
        WK[off + ix(r, x, y)] = pk(p);
        a = p.w;
    }
    if (a != 0u) {
        atomicMax(&wv[0], BIG - x);
        atomicMax(&wv[1], BIG - y);
        atomicMax(&wv[2], x + 1);
        atomicMax(&wv[3], y + 1);
    }
    if (a == 255u && which == 0u) {
        atomicMax(&wb[lid.x], y + 1);
    }
    workgroupBarrier();
    if (li < 4u) {
        let v = atomicLoad(&wv[li]);
        if (v != 0) {
            atomicMax(&AT[vis + li], v);
        }
    }
    if (li < 16u && which == 0u) {
        let v = atomicLoad(&wb[li]);
        let cx = r.x + i32(wid.x * 16u + li);
        if (v != 0 && cx >= 0 && cx < CW) {
            atomicMax(&AT[F.w2.y + 8u + u32(cx)], v);
        }
    }
}

@compute @workgroup_size(16, 16, 1)
fn place_body(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>,
              @builtin(workgroup_id) wid: vec3<u32>) {
    place_pass(0u, id, lid, wid);
}

@compute @workgroup_size(16, 16, 1)
fn place_over(@builtin(global_invocation_id) id: vec3<u32>, @builtin(local_invocation_id) lid: vec3<u32>,
              @builtin(workgroup_id) wid: vec3<u32>) {
    place_pass(1u, id, lid, wid);
}

// ---------------------------------------------------------------- the rim's field (13:14:3b, `take2.rim`)

fn runion(a: vec4<i32>, b: vec4<i32>) -> vec4<i32> {
    if (empty(b)) {
        return a;
    }
    if (empty(a)) {
        return b;
    }
    return vec4<i32>(min(a.xy, b.xy), max(a.zw, b.zw));
}

// the visible box a place pass found (empty when nothing was drawn)
fn seen(base: u32) -> vec4<i32> {
    let x1 = atomicLoad(&AT[base + 2u]);
    if (x1 == 0) {
        return vec4<i32>(0, 0, 0, 0);
    }
    return vec4<i32>(BIG - atomicLoad(&AT[base]), BIG - atomicLoad(&AT[base + 1u]), x1, atomicLoad(&AT[base + 3u]));
}

// this frame's rim box: the outline of body, head and front together, and its margin, on the canvas
fn rim_box(F: Fig) -> vec4<i32> {
    let v = runion(seen(F.w2.y), F.frontv);
    if (empty(v)) {
        return vec4<i32>(0, 0, 0, 0);
    }
    let g = v + vec4<i32>(-RIM_MARGIN, -RIM_MARGIN, RIM_MARGIN, RIM_MARGIN);
    return vec4<i32>(max(g.xy, vec2<i32>(0, 0)), min(g.zw, vec2<i32>(CW, CH)));
}

// the outline's alpha as the CPU's float (`m / 255`)
fn al_at(F: Fig, x: i32, y: i32) -> f32 {
    return fl(WK[F.w1.x + ix(F.rb, x, y)]);
}

struct Px {
    ok: bool,
    x: i32,
    y: i32,
    rr: vec4<i32>,
};

fn rim_px(F: Fig, id: vec3<u32>) -> Px {
    let rr = rim_box(F);
    let x = F.rb.x + i32(id.x);
    let y = F.rb.y + i32(id.y);
    return Px(!empty(rr) && inr(rr, x, y), x, y, rr);
}

@compute @workgroup_size(16, 16, 1)
fn alpha(@builtin(global_invocation_id) id: vec3<u32>) {
    let f = id.z;
    let F = P.f[f];
    let q = rim_px(F, id);
    if (!q.ok) {
        return;
    }
    let a = max(cell_w(F.w0.z, F.pl, q.x, q.y).w, cell_a(f, F.a0.w, F.front, q.x, q.y).w);
    WK[F.w1.x + ix(F.rb, q.x, q.y)] = SC[P.s2.w + a];
}

// distance along the column to the nearest outside pixel, 16 when none is nearer than 15: one thread a column,
// sweeping down and then up
@compute @workgroup_size(64, 1, 1)
fn edt_col(@builtin(global_invocation_id) id: vec3<u32>) {
    let F = P.f[id.z];
    let rr = rim_box(F);
    let x = F.rb.x + i32(id.x);
    if (empty(rr) || x < rr.x || x >= rr.z) {
        return;
    }
    var last = -1000;
    for (var y = rr.y; y < rr.w; y++) {
        var d = 0;
        if (al_at(F, x, y) > 0.5) {
            d = min(y - last, 16);
        } else {
            last = y;
        }
        WK[F.w1.y + ix(F.rb, x, y)] = u32(d);
    }
    var next = 1000000;
    for (var y = rr.w - 1; y >= rr.y; y--) {
        let i = F.w1.y + ix(F.rb, x, y);
        if (WK[i] == 0u) {
            next = y;
        } else {
            WK[i] = min(WK[i], u32(min(next - y, 16)));
        }
    }
}

// the exact distance (below 15) from the columns' distances, and the band it gives (4 to 14 px inside)
@compute @workgroup_size(16, 16, 1)
fn edt_row(@builtin(global_invocation_id) id: vec3<u32>) {
    let F = P.f[id.z];
    let q = rim_px(F, id);
    if (!q.ok) {
        return;
    }
    var best = 1000000u;
    if (WK[F.w1.y + ix(F.rb, q.x, q.y)] == 0u) {
        best = 0u; // outside: no band
    }
    for (var k = -REACH; k <= REACH && best != 0u; k++) {
        let x = q.x + k;
        if (x >= q.rr.x && x < q.rr.z) {
            let c = WK[F.w1.y + ix(F.rb, x, q.y)];
            best = min(best, u32(k * k) + c * c);
        }
    }
    let d = sqrt(f32(best));
    var band = 0.0;
    if (d > 4.0) {
        band = clamp(1.0 - dv(d - 5.0, 9.0, 1.0 / 9.0), 0.0, 1.0);
    }
    WK[F.w1.z + ix(F.rb, q.x, q.y)] = bitcast<u32>(band);
}

fn band_at(F: Fig, x: i32, y: i32) -> f32 {
    return fl(WK[F.w1.z + ix(F.rb, x, y)]);
}

// OpenCV's reflect-101 border
fn refl(i0: i32, n: i32) -> i32 {
    if (n == 1) {
        return 0;
    }
    var i = i0;
    for (var k = 0; k < 64; k++) {
        if (i < 0) {
            i = -i;
        } else if (i >= n) {
            i = 2 * n - 2 - i;
        } else {
            break;
        }
    }
    return i;
}

@compute @workgroup_size(16, 16, 1)
fn blur_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let F = P.f[id.z];
    let q = rim_px(F, id);
    if (!q.ok) {
        return;
    }
    let n = P.rows.z;
    let kk = P.s2.z;
    let r = n / 2;
    let w = rw(q.rr);
    var a = 0.0;
    for (var j = 0; j < n; j++) {
        let x = q.rr.x + refl(q.x - q.rr.x + j - r, w);
        a += al_at(F, x, q.y) * fl(SC[kk + u32(j)]);
    }
    WK[F.w1.w + ix(F.rb, q.x, q.y)] = bitcast<u32>(a);
}

@compute @workgroup_size(16, 16, 1)
fn blur_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let F = P.f[id.z];
    let q = rim_px(F, id);
    if (!q.ok) {
        return;
    }
    let n = P.rows.z;
    let kk = P.s2.z;
    let r = n / 2;
    let h = rh(q.rr);
    // the outline's direction is read only in the band and beside it (as `draw::Cpu`)
    let w = rw(q.rr);
    var need = band_at(F, q.x, q.y) > 0.0;
    need = need || (q.x > q.rr.x && band_at(F, q.x - 1, q.y) > 0.0);
    need = need || (q.x + 1 < q.rr.z && band_at(F, q.x + 1, q.y) > 0.0);
    need = need || (q.y > q.rr.y && band_at(F, q.x, q.y - 1) > 0.0);
    need = need || (q.y + 1 < q.rr.w && band_at(F, q.x, q.y + 1) > 0.0);
    if (!need) {
        return;
    }
    var a = 0.0;
    for (var j = 0; j < n; j++) {
        let y = q.rr.y + refl(q.y - q.rr.y + j - r, h);
        a += fl(WK[F.w1.w + ix(F.rb, q.x, y)]) * fl(SC[kk + u32(j)]);
    }
    WK[F.w2.x + ix(F.rb, q.x, q.y)] = bitcast<u32>(a);
}

// ---------------------------------------------------------------- the canvas, `render.frame`'s layers in order

fn bl(F: Fig, x: i32, y: i32) -> f32 {
    return fl(WK[F.w2.x + ix(F.rb, x, y)]);
}

fn tint(c: vec4<u32>, F: Fig, rr: vec4<i32>, x: i32, y: i32, strength: f32) -> vec4<u32> {
    if (c.w == 0u || empty(rr) || !inr(rr, x, y)) {
        return c;
    }
    let band = fl(WK[F.w1.z + ix(F.rb, x, y)]);
    if (band <= 0.0) {
        return c;
    }
    let w = rw(rr);
    let h = rh(rr);
    let lx = x - rr.x;
    let ly = y - rr.y;
    var gx = 0.0;
    if (w >= 2) {
        if (lx == 0) {
            gx = bl(F, x + 1, y) - bl(F, x, y);
        } else if (lx == w - 1) {
            gx = bl(F, x, y) - bl(F, x - 1, y);
        } else {
            gx = (bl(F, x + 1, y) - bl(F, x - 1, y)) / 2.0;
        }
    }
    var gy = 0.0;
    if (h >= 2) {
        if (ly == 0) {
            gy = bl(F, x, y + 1) - bl(F, x, y);
        } else if (ly == h - 1) {
            gy = bl(F, x, y) - bl(F, x, y - 1);
        } else {
            gy = (bl(F, x, y + 1) - bl(F, x, y - 1)) / 2.0;
        }
    }
    let dx = P.light.x - f32(x);
    let dy = P.light.y - f32(y);
    let n = length(vec2<f32>(dx, dy)) + 1e-3;
    let gn = length(vec2<f32>(gx, gy)) + 1e-6;
    let facing = clamp(-(gx * dx + gy * dy) / (gn * n), 0.0, 1.0);
    let k = band * facing * strength;
    if (k <= 0.0) {
        return c;
    }
    let v = vec3<f32>(c.xyz) * (1.0 - k) + P.rim.xyz * k;
    return vec4<u32>(vec3<u32>(clamp(v, vec3<f32>(0.0), vec3<f32>(255.0))), c.w);
}

fn matched_lap(f: u32, F: Fig, x: i32, y: i32) -> vec4<u32> {
    var lp = cell_a(f, F.a0.z, F.lap, x, y);
    if (lp.w == 0u || x < F.lapv.x || x >= F.lapv.z) {
        return lp;
    }
    let bv = atomicLoad(&AT[F.w2.y + 8u + u32(x)]);
    if (bv == 0) {
        return lp;
    }
    let bott = bv - 1;
    if (y > bott) {
        let sp = cell_w(F.w0.z, F.pl, x, clamp(bott - 2, 0, CH - 1));
        if (sp.w == 255u) {
            lp = vec4<u32>(sp.xyz, lp.w);
        }
    }
    return lp;
}

@compute @workgroup_size(16, 16, 1)
fn compose(@builtin(global_invocation_id) id: vec3<u32>) {
    let r = P.comp;
    let x = r.x + i32(id.x);
    let y = r.y + i32(id.y);
    if (empty(r) || x >= r.z || y >= r.w) {
        return;
    }
    let i = u32(y * CW + x);
    var c = vec4<u32>(up(SC[P.s0.x + i]).xyz, 255u);
    for (var f = 0u; f < 2u; f++) {
        c = over(c, matched_lap(f, P.f[f], x, y));
    }
    let k = vec3<f32>(fl(SC[P.s1.y + i * 3u]), fl(SC[P.s1.y + i * 3u + 1u]), fl(SC[P.s1.y + i * 3u + 2u]));
    c = vec4<u32>(vec3<u32>(min(vec3<f32>(c.xyz) * k, vec3<f32>(255.0))), 255u);
    let t = up(SC[P.s0.w + i]);
    if (t.w != 0u) {
        var shade = 1.0;
        for (var f = 0u; f < 2u; f++) {
            let F = P.f[f];
            if (!empty(F.shadow) && inr(F.shadow, x, y)) {
                shade *= fl(art(f, F.a1.x + ix(F.shadow, x, y)));
            }
        }
        c = over(c, vec4<u32>(vec3<u32>(vec3<f32>(t.xyz) * shade), t.w));
    }
    c = over(c, up(SC[P.s1.x + i]));
    let rr0 = rim_box(P.f[0]);
    let rr1 = rim_box(P.f[1]);
    c = over(c, tint(cell_w(P.f[0].w0.z, P.f[0].pl, x, y), P.f[0], rr0, x, y, BODY_RIM));
    c = over(c, tint(cell_w(P.f[1].w0.z, P.f[1].pl, x, y), P.f[1], rr1, x, y, BODY_RIM));
    c = over(c, tint(cell_a(0u, P.f[0].a0.w, P.f[0].front, x, y), P.f[0], rr0, x, y, FRONT_RIM));
    c = over(c, tint(cell_a(1u, P.f[1].a0.w, P.f[1].front, x, y), P.f[1], rr1, x, y, FRONT_RIM));
    for (var f = 0u; f < 2u; f++) {
        let F = P.f[f];
        if (!empty(F.op)) {
            c = over(c, cell_w(F.w0.w, F.op, x, y));
        }
    }
    WK[P.g.x + ix(r, x, y)] = pk(c);
}

// ---------------------------------------------------------------- Pillow's Lanczos reduction

fn canvas(x: i32, y: i32) -> vec4<u32> {
    if (inr(P.comp, x, y)) {
        return up(WK[P.g.x + ix(P.comp, x, y)]);
    }
    return up(SC[P.s0.y + u32(y * CW + x)]);
}

fn clip8(v: vec3<i32>) -> vec3<u32> {
    return vec3<u32>(clamp(v >> vec3<u32>(22u), vec3<i32>(0), vec3<i32>(255)));
}

@compute @workgroup_size(16, 16, 1)
fn reduce_h(@builtin(global_invocation_id) id: vec3<u32>) {
    let cols = P.red.z - P.red.x;
    let lx = i32(id.x);
    let ly = i32(id.y);
    if (lx >= cols || ly >= P.rows.y - P.rows.x) {
        return;
    }
    let x = P.red.x + lx;
    let r = P.rows.x + ly;
    let ft = SC[P.s1.z + u32(x)];
    let first = i32(ft & 0xffffu);
    let n = i32(ft >> 16u);
    var acc = vec3<i32>(1 << 21u);
    for (var j = 0; j < n; j++) {
        let p = canvas(first + j, r);
        acc += vec3<i32>(p.xyz) * bitcast<i32>(SC[P.s1.w + u32(x) * TAPS + u32(j)]);
    }
    WK[P.g.y + u32(ly * cols + lx)] = pk(vec4<u32>(clip8(acc), 255u));
}

@compute @workgroup_size(16, 16, 1)
fn reduce_v(@builtin(global_invocation_id) id: vec3<u32>) {
    let x = i32(id.x);
    let y = i32(id.y);
    if (x >= W || y >= H) {
        return;
    }
    var c: u32;
    if (inr(P.red, x, y)) {
        let cols = P.red.z - P.red.x;
        let ft = SC[P.s2.x + u32(y)];
        let first = i32(ft & 0xffffu);
        let n = i32(ft >> 16u);
        var acc = vec3<i32>(1 << 21u);
        for (var j = 0; j < n; j++) {
            let p = up(WK[P.g.y + u32((first + j - P.rows.x) * cols + (x - P.red.x))]);
            acc += vec3<i32>(p.xyz) * bitcast<i32>(SC[P.s2.y + u32(y) * TAPS + u32(j)]);
        }
        c = pk(vec4<u32>(clip8(acc), 255u));
    } else {
        c = SC[P.s0.z + u32(y * W + x)];
    }
    WK[P.g.z + u32(y * W + x)] = c;
}

// four RGBA pixels to twelve bytes of packed RGB
@compute @workgroup_size(256, 1, 1)
fn pack(@builtin(global_invocation_id) id: vec3<u32>) {
    let i = id.x + id.y * 65535u * 256u;
    if (i >= u32(W * H / 4)) {
        return;
    }
    let a = WK[P.g.z + i * 4u];
    let b = WK[P.g.z + i * 4u + 1u];
    let c = WK[P.g.z + i * 4u + 2u];
    let d = WK[P.g.z + i * 4u + 3u];
    let o = P.g.w + i * 3u;
    WK[o] = (a & 0xffffffu) | (b << 24u);
    WK[o + 1u] = ((b >> 8u) & 0xffffu) | (c << 16u);
    WK[o + 2u] = ((c >> 16u) & 0xffu) | (d << 8u);
}
