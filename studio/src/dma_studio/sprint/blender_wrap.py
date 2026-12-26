"""Wrap a known-topology MPFB head onto a generated head sculpt, so it animates natively.

Implements 5:4:7k (settings from the recipe variant, 5:4:7d), and with `arkit` set the ARKit face rig of 5:4:15g (blender_arkit), its fixes and eased keys of 5:4:15m and, with `own_parts`, a sculpt's own mouth interior (5:4:15n). Runs in its own `bpy` process (`python -m dma_studio.sprint.blender_wrap build|sheet <params.json>`,
driven by `sprint/wrap.py`); MPFB loads only here and nothing of it is saved but plain mesh data.

  1. MPFB 2.0.18 base human (the stylised one of 5:4:7g) with its bundled face-unit shape keys; its head and
     neck are cut out, lips, the occluded mouth interior and the eye helpers are known from its vertex groups
  2. landmarks on both heads: eye centres (the kit eyeballs on the sculpt, MPFB's eye helpers), eye corners and lid
     apexes (the sculpt's eye opening as carved by the kit, MPFB's lash helpers), brows (painted brow colour, the
     region MPFB's brows-up unit lifts), nose tip, mouth corners, lip top, lip bottom and crease (lip colour and the
     front profile's recess), chin, crown, back, temples, jaw, neck
  3. thin-plate warp (biharmonic RBF with an affine part) of the MPFB head through the landmarks, face-unit motion
     through its clamped local Jacobian; one Catmull-Clark step (keys evaluated through the same subdivision); then a
     shrinkwrap to the sculpt (nearest surface point, smoothed displacement, iterated) everywhere except the lips,
     the mouth interior and the lid margins, which move only by the warp; the same displacement field rides on every
     key; the whole pass is repeated with the lid targets moved by the opening error measured on the render surface
  4. the sculpt's colour, roughness and shading normal (its normal map included) are baked onto the wrapped
     mesh's own UVs (Cycles, selected to active with a cage extrusion)
  5. composite keys (rest_smile, blink, brows_up, smile, visemes A E O M F) over the face units and kit units (blink
     turns the lids about the eyeball, mouth corners held on A E F and drawn in on O and neutral, inner lips kept
     behind the outer, folds near the lips smoothed); kit eyeballs, a fresh mouth
     interior (cavity, teeth, tongue at MPFB's helper positions, lower jaw parts keyed with the jaw); MPFB's mouth bag
     dropped behind the lips
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import bpy  # noqa: I001
import bmesh
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

STUDIO = Path(__file__).resolve().parents[3]

# Composite expression keys over MPFB's bundled face units (its viseme packs are not bundled).
COMPOSITES = {
    "rest_smile": {"expr_mouth-corner-puller": 0.42, "expr_mouth-elevation": 0.08, "expr_mouth-compression": 0.15},
    # blink: the lids turned about the eyeball over the measured opening (kit unit, see sweep_blink)
    "blink": {"kit_blink": 1.0},
    "brows_up": {"expr_eyebrows-left-up": 1.7, "expr_eyebrows-right-up": 1.7, "expr_eyebrows-left-inner-up": 0.8, "expr_eyebrows-right-inner-up": 0.8},
    # smile: broader than the sculpt's rest smile, the tails wound further up and out (kit_seam_flat negative,
    # corners out), the cheeks raised (kit_cheek_raise) and the eyes a little narrowed
    "smile": {"expr_mouth-corner-puller": 1.0, "expr_mouth-retraction": 0.4, "expr_mouth-elevation": 0.25, "expr_eye-left-slit": 0.5,
              "expr_eye-right-slit": 0.5, "kit_seam_flat": -0.7, "kit_corner_in": -0.6, "kit_cheek_raise": 1.0},
    # A, E, O and neutral unwind the sculpt's smile tails (kit_seam_flat): otherwise the corners hook up into them
    "viseme_A": {"expr_mouth-open": 0.38, "expr_mouth-retraction": 0.15, "kit_seam_flat": 0.8},
    # (E's retraction drew the corners back up into the sculpt's smile crease, folding there as hooks: less of it,
    # the corners a little in, the tails unwound fully)
    "viseme_E": {"expr_mouth-open": 0.16, "expr_mouth-retraction": 0.5, "expr_mouth-upward-retraction": 0.1, "kit_seam_flat": 1.0,
                 "kit_corner_in": 0.15},
    # O: MPFB's pursing narrows only the middle of a mouth wrapped this wide; the kit units draw the corners in
    "viseme_O": {"expr_mouth-open": 0.18, "expr_mouth-pursing": 0.7, "expr_mouth-depression": 0.4, "expr_mouth-elevation": 0.2,
                 "kit_mouth_narrow": 0.7, "kit_seam_flat": 1.0},
    "viseme_M": {"expr_mouth-compression": 0.6},
    # F: the upper lip lifts off the upper teeth and the lower lip tucks up and back under their edge
    # (MPFB's upward-retraction drops the lower lip, so the upper lip is raised by elevation instead)
    "viseme_F": {"expr_mouth-elevation": 0.6, "expr_mouth-retraction": 0.2, "kit_lip_tuck": 1.4},
}
# A sculpt made with a closed-mouth smile rests smiling: `neutral` relaxes it (rest_smile then rests at 0)
# (MPFB's corner-puller hardly moves the corners of a mouth wrapped this wide: the kit units bring them in and down)
NEUTRAL = {"kit_corner_in": 0.4, "kit_seam_flat": 1.6, "kit_mouth_narrow": 0.12, "expr_mouth-compression": 0.1}
# The expression sheet: label -> {key: value}
SHEET = {
    "rest": {}, "neutral": {"neutral": 1.0}, "rest_smile": {"rest_smile": 1.0}, "blink": {"blink": 1.0}, "brows_up": {"brows_up": 1.0}, "smile": {"smile": 1.0},
    "A": {"viseme_A": 1.0}, "E": {"viseme_E": 1.0}, "O": {"viseme_O": 1.0}, "M": {"viseme_M": 1.0}, "F": {"viseme_F": 1.0},
}

# Every tunable of the build (formerly DEFAULTS here) is a recipe value: the wrap variant
# `characters.<id>.candidates.<name>.wrap` over `dma_studio.variants.WRAP_DEFAULTS` (5:4:7d); `sprint.wrap`
# resolves and validates them and passes the full settings in the params file.


# --------------------------------------------------------------------------- small helpers


def smoothstep(x):
    x = np.clip(x, 0.0, 1.0)
    return x * x * (3 - 2 * x)


def world_co(ob) -> np.ndarray:
    n = len(ob.data.vertices)
    co = np.empty(n * 3)
    ob.data.vertices.foreach_get("co", co)
    m = np.array(ob.matrix_world)
    return co.reshape(n, 3) @ m[:3, :3].T + m[:3, 3]


def tris_of(me) -> np.ndarray:
    me.calc_loop_triangles()
    t = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("vertices", t)
    return t.reshape(-1, 3)


def bvh_of(co: np.ndarray, tris: np.ndarray) -> BVHTree:
    return BVHTree.FromPolygons([Vector(c) for c in co], tris.tolist())


def sph(d: np.ndarray):
    """Elevation and azimuth of offsets from an eye centre, the eye looking -y."""
    L = np.linalg.norm(d, axis=-1)
    th = np.arcsin(np.clip(d[..., 2] / np.maximum(L, 1e-9), -1, 1))
    ph = np.arctan2(d[..., 0], -d[..., 1])
    return th, ph, L


def on_sphere(c, r, ph, th):
    return c + r * np.array([math.sin(ph) * math.cos(th), -math.cos(ph) * math.cos(th), math.sin(th)])


def vertex_rgb(ob) -> np.ndarray:
    """Per-vertex colour of a generated head from its base-colour texture (as stored, 0-1)."""
    img = None
    for m in ob.data.materials:
        if m and m.use_nodes:
            bsdf = next((n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED"), None)
            if bsdf and bsdf.inputs["Base Color"].links and bsdf.inputs["Base Color"].links[0].from_node.type == "TEX_IMAGE":
                img = bsdf.inputs["Base Color"].links[0].from_node.image
    if img is None:
        img = next(n.image for m in ob.data.materials if m for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image)
    w, h = img.size
    px = np.empty(w * h * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h, w, 4)
    me = ob.data
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers.active.data.foreach_get("uv", uv)
    vi = np.empty(len(me.loops), int)
    me.loops.foreach_get("vertex_index", vi)
    vuv = np.zeros((len(me.vertices), 2))
    vuv[vi] = uv.reshape(-1, 2)
    xs = np.clip((vuv[:, 0] % 1) * (w - 1), 0, w - 1).astype(int)
    ys = np.clip((vuv[:, 1] % 1) * (h - 1), 0, h - 1).astype(int)
    return px[ys, xs, :3]


def laplacian(co, edges, w, iters, lam=0.5):
    co = co.copy()
    n = len(co)
    deg = np.bincount(edges.ravel(), minlength=n).astype(float)
    deg[deg == 0] = 1
    for _ in range(iters):
        acc = np.zeros_like(co)
        np.add.at(acc, edges[:, 0], co[edges[:, 1]])
        np.add.at(acc, edges[:, 1], co[edges[:, 0]])
        co += (acc / deg[:, None] - co) * (lam * w)[:, None]
    return co


def harmonic_fill(d, fixed, edges, iters=500):
    """Values at the free vertices interpolated from the fixed ones (Jacobi iterations of the graph Laplacian)."""
    n = len(d)
    e0 = np.concatenate([edges[:, 0], edges[:, 1]])
    e1 = np.concatenate([edges[:, 1], edges[:, 0]])
    deg = np.bincount(e0, minlength=n).astype(float)
    deg[deg == 0] = 1
    out = d.copy()
    free = ~fixed
    for _ in range(iters):
        avg = np.stack([np.bincount(e0, weights=out[e1, k], minlength=n) for k in range(3)], 1) / deg[:, None]
        out[free] = avg[free]
    return out


def clear_eyes(P, eyes, iris_frac=0.6, margin=0.0012):
    """Push skin out of the kit eyeballs and their cornea bulge (lids sit on, never in, the eye)."""
    P = P.copy()
    for e in eyes.values():
        c, r = e["c"], e["r"]
        d = P - c
        L = np.linalg.norm(d, axis=1)
        near = (L < 1.6 * r) & (d[:, 1] < 0.25 * r)
        if not near.any():
            continue
        u = d[near] / (L[near][:, None] + 1e-12)
        sxy = np.hypot(u[:, 0], u[:, 2])
        k = np.clip(1 - (sxy / (iris_frac * 1.08)) ** 2, 0, 1) * (u[:, 1] < 0)
        rc = r * (1 + 0.09 * k * k) + margin
        Ln = np.maximum(L[near], rc)
        P[near] = c + u * Ln[:, None]
    return P


def edges_of(me) -> np.ndarray:
    e = np.empty(len(me.edges) * 2, dtype=np.int64)
    me.edges.foreach_get("vertices", e)
    return e.reshape(-1, 2)


# --------------------------------------------------------------------------- thin-plate warp


class TPS:
    """3D thin-plate (biharmonic, phi(r) = r) interpolation with an affine part, lightly regularised."""

    def __init__(self, src: np.ndarray, dst: np.ndarray, reg: float = 1e-5):
        n = len(src)
        K = np.linalg.norm(src[:, None] - src[None], axis=2) + reg * np.eye(n)
        P = np.hstack([np.ones((n, 1)), src])
        A = np.zeros((n + 4, n + 4))
        A[:n, :n], A[:n, n:], A[n:, :n] = K, P, P.T
        b = np.zeros((n + 4, 3))
        b[:n] = dst
        sol = np.linalg.solve(A, b)
        self.src, self.W, self.A = src, sol[:n], sol[n:]

    def __call__(self, p: np.ndarray) -> np.ndarray:
        out = np.empty_like(p)
        for i in range(0, len(p), 20000):
            q = p[i : i + 20000]
            U = np.linalg.norm(q[:, None] - self.src[None], axis=2)
            out[i : i + 20000] = U @ self.W + self.A[0] + q @ self.A[1:]
        return out


def similarity(src, dst):
    """Umeyama: scale, rotation, translation taking src onto dst (least squares)."""
    ms, md = src.mean(0), dst.mean(0)
    a, b = src - ms, dst - md
    U, S, Vt = np.linalg.svd(b.T @ a / len(src))
    D = np.eye(3)
    D[2, 2] = np.sign(np.linalg.det(U @ Vt))
    R = U @ D @ Vt
    s = np.trace(np.diag(S) @ D) / (a**2).sum(1).mean()
    return s, R, md - s * R @ ms


# --------------------------------------------------------------------------- landmarks


LID_FRACS = (0.15, 0.35, 0.5, 0.65, 0.85)


def lid_points(c, r, ph_all, th_all, upper_mask, lower_mask, dense=False):
    """Inner and outer corner of one eye opening and its upper and lower lid line at fractions of the way between
    them, as points on its eyeball sphere (the same definition on both heads, so the warp lays one opening on the
    other). `dense`: the points are a filled opening (percentiles per window); else rim samples."""
    side = 1.0 if c[0] > 0 else -1.0
    both = upper_mask | lower_mask
    ph, th = ph_all[both], th_all[both]
    k = ph * side  # grows toward the outer corner
    if dense:
        k_in, k_out = np.percentile(k, [0.5, 99.5])
    else:
        k_in, k_out = k.min(), k.max()
    span = k_out - k_in
    near_in = k < k_in + 0.06 * span
    near_out = k > k_out - 0.06 * span
    pts = {
        "eye_in": on_sphere(c, r, k_in * side, np.median(th[near_in])),
        "eye_out": on_sphere(c, r, k_out * side, np.median(th[near_out])),
    }
    ku, tu = ph_all[upper_mask] * side, th_all[upper_mask]
    kl, tl = ph_all[lower_mask] * side, th_all[lower_mask]
    for f in LID_FRACS:
        kf = k_in + f * span
        for nm, kk, tt, q in (("lid_up", ku, tu, 97), ("lid_lo", kl, tl, 3)):
            win = np.abs(kk - kf) < 0.07 * span
            if win.sum() < 2:
                win = np.argsort(np.abs(kk - kf))[:3]
            v = np.percentile(tt[win], q) if dense else (tt[win].min() if q > 50 else tt[win].max())  # lash roots
            pts[f"{nm}{int(f * 100)}"] = on_sphere(c, r, kf * side, v)
    return pts


def visible_opening(bvh, c, r) -> np.ndarray:
    """The eye's visible opening as seen from the front: points of the eyeball sphere that a ray along +y meets
    before any lid (an orthographic grid over the eye)."""
    vis = []
    for x in np.linspace(c[0] - 1.3 * r, c[0] + 1.3 * r, 105):
        for z in np.linspace(c[2] - 1.1 * r, c[2] + 1.1 * r, 89):
            q = r * r - (x - c[0]) ** 2 - (z - c[2]) ** 2
            if q <= 0:
                continue
            yb = c[1] - math.sqrt(q)
            hit = bvh.ray_cast(Vector((x, c[1] - 0.3, z)), Vector((0, 1, 0)), 0.6)
            if hit[0] is None or yb < hit[0].y - 1e-4:
                vis.append((x, yb, z))
    return np.array(vis).reshape(-1, 3)


def opening_lids(c, r, vis) -> dict:
    """Corners and lid points (`lid_points`) of a filled visible opening."""
    th, ph, _ = sph(vis - c)
    mid = np.zeros(len(vis))
    bins = np.linspace(ph.min(), ph.max() + 1e-9, 15)
    for b0, b1 in zip(bins[:-1], bins[1:]):
        m = (ph >= b0) & (ph < b1)
        if m.sum():
            mid[m] = (th[m].max() + th[m].min()) / 2
    return lid_points(c, r, ph, th, th >= mid, th < mid, dense=True)


def subdiv_eval(me, co: np.ndarray, levels: int = 1):
    """Positions and triangles of `me` at coordinates `co` after `levels` Catmull-Clark steps (the render surface)."""
    m2 = me.copy()
    o = bpy.data.objects.new("wrap_eval_tmp", m2)
    bpy.context.scene.collection.objects.link(o)
    if m2.shape_keys:
        o.shape_key_clear()
    m2.vertices.foreach_set("co", co.ravel())
    m2.update()
    md = o.modifiers.new("ss", "SUBSURF")
    md.levels = md.render_levels = levels
    bpy.context.view_layer.update()
    dg = bpy.context.evaluated_depsgraph_get()
    ev = o.evaluated_get(dg)
    tm = ev.to_mesh()
    a = np.empty(len(tm.vertices) * 3)
    tm.vertices.foreach_get("co", a)
    t = tris_of(tm)
    ev.to_mesh_clear()
    bpy.data.objects.remove(o, do_unlink=True)
    bpy.data.meshes.remove(m2)
    return a.reshape(-1, 3), t


def lid_correct(me, P, eyes, lm_src, lm_t, gain, max_deg=12.0, extra=(0.0, 0.0)):
    """Measure the wrapped rest opening of each eye on its render surface against the sculpt's (the same corner and
    lid points) and, if `lm_t` is given, move those warp targets the other way by `gain` of the error (angles on
    the eyeball). Returns the mean and largest absolute error in degrees per eye."""
    Q, T = subdiv_eval(me, P)
    bvh = bvh_of(Q, T)
    out = {}
    for sd, e in eyes.items():
        c, r = e["c"], e["r"]
        vis = visible_opening(bvh, c, r)
        if len(vis) < 20:
            out[sd] = None
            continue
        got = opening_lids(c, r, vis)
        errs = []
        for k, v in got.items():
            th_s, ph_s, _ = sph(lm_src[f"{k}_{sd}"] - c)
            # `extra` (degrees) closes the target a little more than the sculpt's measured opening: the sculpt's
            # lids overlap the cornea bulge, which a sphere measure misses, so the wrap still read wider by eye
            th_s = th_s - math.radians(extra[0]) if k.startswith("lid_up") else th_s + math.radians(extra[1]) if k.startswith("lid_lo") else th_s
            th_w, ph_w, _ = sph(v - c)
            dth, dph = float(th_s - th_w), float(ph_s - ph_w)
            errs.append(math.degrees(math.hypot(dth, dph)))
            if lm_t is not None:
                th_t, ph_t, _ = sph(lm_t[f"{k}_{sd}"] - c)
                lim = math.radians(max_deg)
                lm_t[f"{k}_{sd}"] = on_sphere(c, r, float(ph_t + np.clip(gain * dph, -lim, lim)), float(th_t + np.clip(gain * dth, -lim, lim)))
        out[sd] = [round(float(np.mean(errs)), 2), round(float(np.max(errs)), 2), len(vis)]
    return out


def sweep_blink(me, P, eyes, close=(0.22, 0.30), up_band=(0.06, 0.6), lo_band=(0.03, 0.3), lift=0.0004, tint=(0.22, 0.55), smooth=4, wl_r=(1.35, 1.9), out_fade=(0.05, 0.35), corner_smooth=0, corner_relax=0, arc=0.0, lash_w=0.05, overlap=0.0, inner_relax=0, lo_fade=(0.25, 0.35)):
    """A blink made by turning the lids about the eyeball centre (the eye's x axis): per azimuth, the upper lid's
    edge comes down to `close[0]` of the way from the lower lid's edge to the upper's and the lower lid's edge rises
    to `close[1]`, so they meet on a gentle downward arc (the closed eye's lash line). The lid skin turns rigidly
    out to `band[0]` (radians of elevation past its edge) and less to nothing at `band[1]`, so the lid stretches
    over the crease, not the margin, and the brow and cheek stay put. The turned upper lid sits `lift` further out
    so it closes over the lower one. Lid edges come from the rest surface's measured visible opening.
    Returns the per-vertex motion (smoothed `smooth` times), a lid mask (the turned upper lid out to `tint` past its
    edge, fading, the lower lid's margin and the skin past the outer corner: the sculpt's lashes, lash line and eye
    white are painted on that skin and would show on the closed lid) and a lid-edge score (front of the upper lid at
    the opening's rim, between the corners: lash roots and the closed lid's drawn lash line)."""
    Q, T = subdiv_eval(me, P)
    bvh = bvh_of(Q, T)
    dv = np.zeros_like(P)
    mask = np.zeros(len(P))
    edge = np.zeros(len(P))
    oc = np.zeros(len(P))
    ic = np.zeros(len(P))
    for e in eyes.values():
        c, r = e["c"], e["r"]
        side = 1.0 if c[0] > 0 else -1.0
        # the opening as seen from the front and from up to 30 degrees either side (its far ends wrap round the eyeball:
        # measured from the front only, a sliver of eyeball still showed past the closed outer corner)
        vis = []
        for yaw in (-0.55, -0.3, 0.0, 0.3, 0.55):
            cy, sy = math.cos(yaw), math.sin(yaw)
            Rz = np.array([[cy, -sy, 0], [sy, cy, 0], [0, 0, 1]])
            v_ = visible_opening(bvh_of((Q - c) @ Rz.T + c, T), c, r)
            if len(v_):
                vis.append((v_ - c) @ Rz + c)
        vis = np.concatenate(vis) if vis else np.zeros((0, 3))
        if len(vis) < 50:
            continue
        th_v, ph_v, _ = sph(vis - c)
        k_v = ph_v * side
        k_in, k_out = np.percentile(k_v, [0.5, 99.5])
        ks = np.linspace(k_in, k_out, 25)
        hw = 0.6 * (ks[1] - ks[0])
        tu = np.array([np.percentile(th_v[np.abs(k_v - kk) < hw], 97) if (np.abs(k_v - kk) < hw).sum() > 2 else np.nan for kk in ks])
        tl = np.array([np.percentile(th_v[np.abs(k_v - kk) < hw], 3) if (np.abs(k_v - kk) < hw).sum() > 2 else np.nan for kk in ks])
        mid = (tu + tl) / 2
        ok = ~np.isnan(tu)
        ks, tu, tl, mid = ks[ok], tu[ok], tl[ok], mid[ok]
        sm = np.array([0.25, 0.5, 0.25])
        tu = np.convolve(np.pad(tu, 1, mode="edge"), sm, "valid")
        tl = np.convolve(np.pad(tl, 1, mode="edge"), sm, "valid")
        d = P - c
        th, ph, L = sph(d)
        k = ph * side
        near = (L < 2.6 * r) & (d[:, 1] < 0.3 * r)
        kc = np.clip(k, ks[0], ks[-1])
        Tu, Tl = np.interp(kc, ks, tu), np.interp(kc, ks, tl)
        H = np.maximum(Tu - Tl, 0)
        out = np.maximum(ks[0] - k, k - ks[-1])  # past a corner: the turn fades out (past the outer corner
        # only after 0.05 rad: the eyeball's far side still shows there to a camera off to that side)
        wk = np.where(k > ks[-1], 1 - smoothstep((k - ks[-1] - out_fade[0]) / (out_fade[1] - out_fade[0])), 1 - smoothstep(np.maximum(out, 0) / 0.3))
        wl = 1 - smoothstep((L / r - wl_r[0]) / (wl_r[1] - wl_r[0]))  # lid skin, not the nose bridge or brow
        wgt = wk * wl * near
        upper = th > (Tu + Tl) / 2
        a, b = up_band
        fu = 1 - smoothstep((th - Tu - a) / (b - a))
        a2, b2 = lo_band
        fl = 1 - smoothstep((Tl - th - a2) / (b2 - a2))
        if arc > 0:  # the lids meet on a gentle downward arc: the chord between the corners' meeting points,
            # sagging `arc` radians at the middle (meeting on the lower lid's own line read as a flat slit)
            kn = (kc - ks[0]) / (ks[-1] - ks[0])
            m0, m1 = tl[0] + close[0] * (tu[0] - tl[0]), tl[-1] + close[0] * (tu[-1] - tl[-1])
            mq = m0 + (m1 - m0) * kn - arc * np.sin(np.pi * np.clip(kn, 0, 1))
            mq = np.clip(mq, Tl + 0.02 * H, Tu - 0.05 * H)
            # the lower lid's rise fades smoothly toward and past the outer corner (`lo_fade`: from that far inside
            # it to that far past it), the upper lid coming down to wherever it is (cut off at the corner, the
            # lower lid's rise sheared the skin below the corner into a fold)
            fkl = 1 - smoothstep((k - ks[-1] + lo_fade[0]) / (lo_fade[0] + lo_fade[1]))
            mq = Tl + (mq - Tl) * fkl
            # (the upper lid's edge passes `overlap` below the lower's, over it: meeting edge to edge left a slit)
            dth = np.where(upper, -(Tu - mq + overlap) * fu, (mq - Tl) * fl) * wgt
        else:
            dth = np.where(upper, -(Tu - (Tl + close[0] * H)) * fu, close[1] * H * fl) * wgt
        dL = np.where(upper, lift * fu, 0.0) * wgt
        th2, L2 = th + dth, L + dL
        new = np.stack([np.sin(ph) * np.cos(th2), -np.cos(ph) * np.cos(th2), np.sin(th2)], 1) * L2[:, None] + c
        sel = wgt > 1e-4
        dv[sel] = new[sel] - P[sel]
        t0, t1 = tint
        mu = upper * (1 - smoothstep((th - Tu - t0) / (t1 - t0)))
        ml = ~upper * (1 - smoothstep((Tl - th - 0.08) / 0.25))
        mask = np.maximum(mask, np.maximum(mu, ml) * wk * wl * (L < 2.6 * r) * (d[:, 1] < 0.9 * r))
        # past the outer corner: the sculpt's painted eye ran further out than the kit eye (a lash flick and a
        # fleck of eye white baked on the skin there), left hanging beside a closed eye
        past = k - ks[-1]
        mo = (past > -0.15) * (1 - smoothstep((past - 0.5) / 0.3)) * (1 - smoothstep((np.abs(th - (Tu + Tl) / 2) - 0.35) / 0.25))
        mask = np.maximum(mask, mo * wl * (L < 2.6 * r) * (d[:, 1] < 0.9 * r))
        # around the outer corner, where the turned lid meets the still skin past it (bunched into a fold there)
        oc = np.maximum(oc, (1 - smoothstep((np.abs(k - ks[-1] - 0.1) - 0.15) / 0.2)) * wl * near)
        # ... and around the inner corner's lower lid (risen against the nose side it bunched into a bump)
        ic = np.maximum(ic, ~upper * (1 - smoothstep((np.abs(k - ks[0] - 0.05) - 0.15) / 0.2)) * wl * near)
        win = 1 - smoothstep(np.maximum(out, 0) / 0.12)  # the lash line ends at the corners (not onto the nose)
        edge = np.maximum(edge, upper * near * win * (L < 1.3 * r) * np.exp(-(((th - Tu) / lash_w) ** 2)) * np.clip(-d[:, 1] / r, 0, 1))
    edges = edges_of(me)
    region = laplacian((np.abs(dv).sum(1) > 0)[:, None].astype(float), edges, np.ones(len(P)), 2)[:, 0] > 0
    dv = laplacian(dv, edges, region.astype(float), smooth)
    if corner_smooth:
        dv = laplacian(dv, edges, oc, corner_smooth)
    if corner_relax:  # the closed lid's surface itself relaxed there (the wrap leaves small lumps at the outer
        # corner that the open eye's lashes hide; turned down over the shut eye they read as a bunched fold)
        dv = laplacian(P + dv, edges, oc, corner_relax) - P
    if inner_relax:
        dv = laplacian(dv, edges, ic, corner_smooth)
        dv = laplacian(P + dv, edges, ic, inner_relax) - P
    return dv, mask, edge

def clean_ring(vc, fixed, mask, edges, reach=12):
    """Colours for a harmonic fill over `mask`: the fixed vertices near it that are darker or redder than their
    median (crease shadow, lid-margin or corner paint running on past the mask) are set to that median first, so
    they do not bleed in as a smudge or notch."""
    near = laplacian(mask[:, None].astype(float), edges, np.ones(len(mask)), reach)[:, 0] > 1e-3
    ring = fixed & near
    out = vc.copy()
    if ring.sum() > 10:
        lw = np.array([0.2126, 0.7152, 0.0722])
        med = np.median(vc[ring], axis=0)
        red = vc[:, 0] / np.maximum(vc[:, 1], 1e-4)
        bad = ring & ((vc @ lw < 0.9 * float(med @ lw)) | (red > 1.1 * med[0] / max(med[1], 1e-4)))
        out[bad] = med
    return out


def tint_lid(lidcol, vcl, P, eyes, lidm, ring, mid_x):
    """5:4:15v: the closed lid's colour (linear) at its own luminance in the hue of the skin round each eye: the
    median of `vcl` (linear) over a ring `ring[0]` to `ring[1]` eye radii from the eyeball's centre, in front of
    it, off the lid mask, without samples under 0.85 of its median luminance (brow and lash paint)."""
    lw = np.array([0.2126, 0.7152, 0.0722])
    out = lidcol.copy()
    tints = {}
    for s, e in eyes.items():
        c, r = e["c"], e["r"]
        dd = np.linalg.norm(P - c, axis=1) / r
        rg = (dd > ring[0]) & (dd < ring[1]) & (P[:, 1] < c[1]) & (lidm < 0.02)
        if rg.sum() < 20:
            continue
        x = vcl[rg]
        lum = x @ lw
        tc = np.median(x[lum >= 0.85 * np.median(lum)], axis=0)
        side = (P[:, 0] > mid_x) == (c[0] > mid_x)
        out[side] = tc[None] * ((lidcol[side] @ lw) / max(float(tc @ lw), 1e-6))[:, None]
        tints[s] = [round(float(v), 4) for v in tc]
    return out, tints


def seam_lash(me, P, dv, eyes, edges, width):
    """5:4:15v: the closed lid's lash line where the closed lids visibly meet. The blink pose (`P + dv`) is ray-cast
    from the front in columns 0.5 mm apart; per column the seam is the last hit on the turned upper lid (cage
    vertices moved down over 0.2 mm) above a hit on anything else. Each vertex's weight is exp(-(d/width)^2) of
    its blink-pose distance to the nearest seam point, smoothed twice, its 95th percentile scaled to 1."""
    Pb = P + dv
    Q, T = subdiv_eval(me, Pb)
    bvh = bvh_of(Q, T)
    kd = KDTree(len(Pb))
    for i, c in enumerate(Pb):
        kd.insert(c, i)
    kd.balance()
    up = dv[:, 2] < -0.0002
    qlab = np.array([up[kd.find(q)[1]] for q in Q])
    seam = []
    for e in eyes.values():
        c, r = e["c"], e["r"]
        for x in np.arange(c[0] - 1.1 * r, c[0] + 1.1 * r, 0.0005):
            prev = None
            for z in np.arange(c[2] + 0.6 * r, c[2] - 0.8 * r, -0.0001):
                loc, _n, fi, _d = bvh.ray_cast(Vector((x, c[1] - 3 * r, z)), Vector((0.0, 1.0, 0.0)))
                if loc is None:
                    prev = None
                    continue
                lab = int(qlab[T[fi]].sum()) >= 2
                if prev is not None and prev[0] and not lab:
                    seam.append(prev[1])
                    break
                prev = (lab, np.array(loc))
    if not seam:
        return np.zeros(len(P)), 0
    seam = np.array(seam)
    ks = KDTree(len(seam))
    for i, c in enumerate(seam):
        ks.insert(c, i)
    ks.balance()
    ds = np.array([ks.find(q)[2] for q in Pb])
    w = np.exp(-((ds / width) ** 2))
    w = laplacian(w[:, None], edges, (ds < 4 * width).astype(float), 2)[:, 0]
    hi = float(np.percentile(w[w > 0.05], 95)) if (w > 0.05).any() else 1.0
    return np.clip(w / max(hi, 1e-3), 0, 1), len(seam)


def under_lip_clone(me, P, mouth, img, top, bottom, shift, gain):
    """5:4:15w: repaint the baked colour (`img`, as stored) on the skin from `top` to `bottom` below the lower lip's
    edge (from the lower lip's lowest point up to each mouth corner as the fourth power of the distance across; fading over 0.7 mm at the top and
    3 mm at the bottom, and out past 0.8 of the mouth's half-width) with the darker of the bake `shift` and 1.6
    `shift` straight below it, times `gain`: the stubble and the groove's shade under the lip. Per texel, on the skin's own UV island. Returns the
    number of texels repainted."""
    cl, cr, lo = mouth["corner_L"], mouth["corner_R"], mouth["lip_lo"]
    mx, hw = (cl[0] + cr[0]) / 2, (cl[0] - cr[0]) / 2

    def mask(X):
        u = np.clip((X[:, 0] - mx) / hw, -1, 1)
        edge = lo[2] + (np.where(u > 0, cl[2], cr[2]) - lo[2]) * u ** 4
        dz = edge - X[:, 2]
        m = smoothstep((dz - top) / 0.0007) * (1 - smoothstep((dz - bottom) / 0.003))
        m *= 1 - smoothstep((np.abs(X[:, 0] - mx) / hw - 0.8) / 0.25)
        return m * (X[:, 1] < lo[1] + 0.03)

    uv = np.empty(len(me.loops) * 2)
    me.uv_layers["UVMap"].data.foreach_get("uv", uv)
    lu = uv.reshape(-1, 2)
    vi = np.empty(len(me.loops), int)
    me.loops.foreach_get("vertex_index", vi)
    me.calc_loop_triangles()
    tl = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("loops", tl)
    tl = tl.reshape(-1, 3)
    mv = mask(P)
    hot = np.flatnonzero((mv[vi[tl]] > 0).any(1))
    if not len(hot):
        return 0
    # the skin's own UV island round the band (a vertex on the lips' inner edge also has loops in the mouth's)
    cu = np.median(lu[tl[hot]].reshape(-1, 2), axis=0)
    isl = (np.linalg.norm(lu[tl] - cu, axis=2) < 0.15).all(1)
    hot = hot[isl[hot]]
    skin = np.flatnonzero(isl)
    bvh = bvh_of(P, vi[tl[skin]])
    w_, h_ = img.size
    px = np.empty(w_ * h_ * 4, np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h_, w_, 4)
    src = px.copy()

    def bary(p, a, b, c):
        v0, v1, v2 = b - a, c - a, p - a
        d00, d01, d11 = (v0 * v0).sum(-1), (v0 * v1).sum(-1), (v1 * v1).sum(-1)
        d20, d21 = (v2 * v0).sum(-1), (v2 * v1).sum(-1)
        den = d00 * d11 - d01 * d01
        den = np.where(np.abs(den) < 1e-30, 1e-30, den)
        v = (d11 * d20 - d01 * d21) / den
        w = (d00 * d21 - d01 * d20) / den
        return 1 - v - w, v, w

    n = 0
    for t in hot:
        U = lu[tl[t]] * np.array([w_ - 1, h_ - 1])
        x0, y0 = np.floor(U.min(0)).astype(int)
        x1, y1 = np.ceil(U.max(0)).astype(int)
        gx, gy = np.meshgrid(np.arange(max(x0, 0), min(x1, w_ - 1) + 1), np.arange(max(y0, 0), min(y1, h_ - 1) + 1))
        G = np.stack([gx.ravel(), gy.ravel()], 1).astype(float)
        a, b, c = bary(G, U[0], U[1], U[2])
        ins = (a >= -1e-6) & (b >= -1e-6) & (c >= -1e-6)
        if not ins.any():
            continue
        G, a, b, c = G[ins], a[ins], b[ins], c[ins]
        X = a[:, None] * P[vi[tl[t, 0]]] + b[:, None] * P[vi[tl[t, 1]]] + c[:, None] * P[vi[tl[t, 2]]]
        m = mask(X)
        for k in np.flatnonzero(m > 1e-3):
            got = []
            for sh in (shift, 1.6 * shift):  # the darker of two samples below: the stubble there is sparser
                loc, _n, fi, _d = bvh.find_nearest(Vector(X[k] - np.array([0.0, 0.0, sh])))
                if loc is None:
                    continue
                tt = tl[skin[fi]]
                A, B, C = P[vi[tt]]
                ba, bb, bc = bary(np.array(loc), A, B, C)
                su = (ba * lu[tt[0]] + bb * lu[tt[1]] + bc * lu[tt[2]]) * np.array([w_ - 1, h_ - 1])
                sx, sy = int(round(su[0])), int(round(su[1]))
                if 0 <= sx < w_ and 0 <= sy < h_:
                    got.append(src[sy, sx, :3])
            if not got:
                continue
            cs = min(got, key=lambda c_: float(c_ @ np.array([0.2126, 0.7152, 0.0722])))
            gx_, gy_ = int(G[k, 0]), int(G[k, 1])
            px[gy_, gx_, :3] = (1 - m[k]) * src[gy_, gx_, :3] + m[k] * gain * cs
            n += 1
    img.pixels.foreach_set(px.ravel())
    img.update()
    return n


def trim_hair(cv, P, tris, eyes, gap, front):
    """5:4:15v: remove the scalp strands of hair-curves object `cv` that hang onto the bare forehead: any point
    over front-facing skin above the brows (two eye radii above the eye centres, out to 1.5 eye radii past them),
    under 3 mm from it across the view and at most `front` in front of it, where that skin is over `gap` from
    every root. Returns the number removed."""
    pts, off = _strand_roots(cv)
    roots = pts[off[:-1]]
    fn = np.cross(P[tris[:, 1]] - P[tris[:, 0]], P[tris[:, 2]] - P[tris[:, 0]])
    vn = np.zeros_like(P)
    for k in range(3):
        np.add.at(vn, tris[:, k], fn)
    vn /= np.maximum(np.linalg.norm(vn, axis=1, keepdims=True), 1e-12)
    es = list(eyes.values())
    zc = max(e["c"][2] + 2 * e["r"] for e in es)
    xs = [e["c"][0] for e in es]
    rr = max(e["r"] for e in es)
    fr = (vn[:, 1] < -0.3) & (P[:, 2] > zc) & (P[:, 0] > min(xs) - 1.5 * rr) & (P[:, 0] < max(xs) + 1.5 * rr)
    if fr.sum() < 10:
        return 0
    kr = KDTree(len(roots))
    for i, c in enumerate(roots):
        kr.insert(c, i)
    kr.balance()
    Vf = P[fr]
    bare = np.array([kr.find(q)[2] > gap for q in Vf])
    kf = KDTree(len(Vf))
    for i, c in enumerate(Vf):
        kf.insert((c[0], 0.0, c[2]), i)
    kf.balance()
    cid = np.repeat(np.arange(len(off) - 1), np.diff(off))
    near = (pts[:, 2] > zc - 0.005) & (pts[:, 1] < Vf[:, 1].max() + 0.003)
    bad = set()
    for i in np.flatnonzero(near):
        q = pts[i]
        _co, j, dxz = kf.find((q[0], 0.0, q[2]))
        if dxz < 0.003 and bare[j] and -0.003 < Vf[j, 1] - q[1] < front:
            bad.add(int(cid[i]))
    if bad:
        cv.data.remove_curves(indices=sorted(bad))
    return len(bad)


def clamped_jacobian(f, X, lo, hi, eps=1e-4) -> np.ndarray:
    """Per point, the Jacobian of the map `f` (central differences) with its singular values clamped to [lo, hi]."""
    J = np.empty((len(X), 3, 3))
    for a in range(3):
        e = np.zeros(3)
        e[a] = eps
        J[:, :, a] = (f(X + e) - f(X - e)) / (2 * eps)
    U, S, Vt = np.linalg.svd(J)
    S = np.clip(S, lo, hi)
    return np.einsum("nij,nj,njk->nik", U, S, Vt)


def unfold(P, dv, tris, edges, region, iters=100, relax=False):
    """Smooth a key's motion where it folds the surface over (faces turned past 90 degrees from their rest normal),
    within `region` (around the lips): the inner lip rolled out at the mouth corners shows as fins. With `relax`,
    the second half of the passes relaxes the surface itself there (where the rest shape's own deep crease folds
    over under any smooth motion, as a smiling sculpt's corners do when a viseme opens them). Returns the
    smoothed motion and [flipped faces before, after]."""
    def nrm(X):
        return np.cross(X[tris[:, 1]] - X[tris[:, 0]], X[tris[:, 2]] - X[tris[:, 0]])

    n0 = nrm(P)
    reg_t = region[tris].any(1)
    dv = dv.copy()
    first = None
    nflip = 0
    for it_ in range(iters):
        flip = reg_t & ((nrm(P + dv) * n0).sum(1) < 0)
        nflip = int(flip.sum())
        first = nflip if first is None else first
        if not nflip:
            break
        bad = np.zeros(len(P), bool)
        bad[tris[flip].ravel()] = True
        for _ in range(2):  # and two rings around them
            nb = bad.copy()
            nb[edges[bad[edges[:, 0]], 1]] = True
            nb[edges[bad[edges[:, 1]], 0]] = True
            bad = nb
        if relax and it_ >= iters // 2:
            dv = laplacian(P + dv, edges, bad.astype(float), 3) - P
        else:
            dv = laplacian(dv, edges, bad.astype(float), 3)
    return dv, [first or 0, nflip]


def chin_bottom(co: np.ndarray, front: np.ndarray, lm: dict) -> np.ndarray:
    """The chin's underside at the midline: the lowest outer point under the chin's front within 20 mm (scaled by
    the inter-ocular distance) behind it (the neck's front lies further back)."""
    s = float(np.linalg.norm(lm["eye_c_L"] - lm["eye_c_R"])) / 0.08
    c = lm["chin"]
    m = front & (np.abs(co[:, 0] - c[0]) < 0.003 * s) & (co[:, 2] < c[2]) & (co[:, 1] < c[1] + 0.02 * s)
    return co[m][np.argmin(co[m][:, 2])] if m.any() else c - np.array([0.0, -0.01 * s, 0.01 * s])


def common_landmarks(co: np.ndarray, front: np.ndarray, eyes: dict, mouth: dict, scale: float) -> dict:
    """Landmarks found the same way on both heads from geometry, once eyes and mouth are known.
    `front`: vertices on the outer surface; `scale`: interocular distance / 0.08."""
    s = scale
    out = {}
    cx = (eyes["L"]["c"][0] + eyes["R"]["c"][0]) / 2
    eye_z = (eyes["L"]["c"][2] + eyes["R"]["c"][2]) / 2
    mid = front & (np.abs(co[:, 0] - cx) < 0.004 * s)
    band = mid & (co[:, 2] < eye_z - 0.01 * s) & (co[:, 2] > mouth["crease"][2] + 0.008 * s)
    out["nose"] = co[band][np.argmin(co[band][:, 1])]
    lo = mouth["lip_lo"][2]
    ch = mid & (co[:, 2] < lo - 0.008 * s) & (co[:, 2] > lo - 0.05 * s)
    out["chin"] = co[ch][np.argmin(co[ch][:, 1])]
    out["crown"] = co[np.argmax(co[:, 2])]
    bk = (np.abs(co[:, 0] - cx) < 0.006 * s) & (co[:, 2] > eye_z - 0.01 * s) & (co[:, 2] < eye_z + 0.03 * s)
    out["back"] = co[bk][np.argmax(co[bk][:, 1])]
    half_y = out["nose"][1] + 0.5 * (out["back"][1] - out["nose"][1])
    for nm, z in (("temple", (eyes["L"]["brow"][2] + eyes["R"]["brow"][2]) / 2), ("jaw", mouth["crease"][2] - 0.01 * s)):
        lvl = (np.abs(co[:, 2] - z) < 0.003 * s) & (co[:, 1] < half_y)
        for sd, sg in (("L", 1), ("R", -1)):
            m = lvl & (np.sign(co[:, 0] - cx) == sg)
            out[f"{nm}_{sd}"] = co[m][np.argmax(np.abs(co[m][:, 0] - cx))]
    # ears: the outermost point at ear height (between the eyes and the nose tip), behind the face
    ear = (co[:, 2] < eye_z) & (co[:, 2] > eye_z - 0.035 * s) & (co[:, 1] > out["nose"][1] + 0.35 * (out["back"][1] - out["nose"][1]))
    for sd, sg in (("L", 1), ("R", -1)):
        m = ear & (np.sign(co[:, 0] - cx) == sg)
        if m.any():
            out[f"ear_{sd}"] = co[m][np.argmax(np.abs(co[m][:, 0] - cx))]
    # the neck at two levels below the chin: front, back and both sides (the neck tube must land on the sculpt's)
    for lv, dz in (("neck1", 0.026), ("neck2", 0.04)):
        nz = out["chin"][2] - dz * s
        ring = np.abs(co[:, 2] - nz) < 0.006 * s
        mid_r = ring & (np.abs(co[:, 0] - cx) < 0.008 * s)
        if mid_r.sum() < 2:
            continue
        yf = co[mid_r][:, 1].min()
        yb = co[mid_r][:, 1].max()
        out[f"{lv}_front"] = np.array([cx, yf, nz])
        out[f"{lv}_back"] = np.array([cx, yb, nz])
        side = ring & (co[:, 1] > yf + 0.2 * (yb - yf)) & (co[:, 1] < yf + 0.8 * (yb - yf))
        for sd, sg in (("L", 1), ("R", -1)) if lv == "neck1" else ():
            m = side & (np.sign(co[:, 0] - cx) == sg)
            if m.any():
                out[f"{lv}_{sd}"] = np.array([cx + sg * np.abs(co[m][:, 0] - cx).max(), (yf + yb) / 2, nz])
    for sd in ("L", "R"):
        e = eyes[sd]
        out[f"eye_c_{sd}"] = e["c"]
        out[f"brow_{sd}"] = e["brow"]
        for k, v in e["lid"].items():
            out[f"{k}_{sd}"] = v
    for k in ("corner_L", "corner_R", "lip_up", "lip_lo", "crease", "crease_L", "crease_R"):
        out[k] = mouth[k]
    return out


def mpfb_landmarks(rest, g, deltas, outer):
    eyes = {}
    for sd, s in (("L", "l"), ("R", "r")):
        e = rest[g[f"helper-{s}-eye"]]
        c = e.mean(0)
        r = float(np.linalg.norm(e - c, axis=1).mean())
        up = rest[g[f"helper-{s}-eyelashes-2"]]
        lo = rest[g[f"helper-{s}-eyelashes-1"]]
        pts = np.vstack([up, lo])
        th, ph, _ = sph(pts - c)
        um = np.zeros(len(pts), bool)
        um[: len(up)] = True
        lid = lid_points(c, r, ph, th, um, ~um)
        d = np.linalg.norm(deltas[f"expr_eyebrows-{'left' if s == 'l' else 'right'}-up"], axis=1)
        sel = (d > 0.6 * d.max()) & outer
        brow = rest[sel].mean(0)
        brow = rest[outer][np.argmin(np.linalg.norm(rest[outer] - brow, axis=1))]
        eyes[sd] = {"c": c, "r": r, "lid": lid, "brow": brow}
    L = rest[g["lips"]]
    cx = 0.0
    mouth = {}
    il, ir = np.argmax(L[:, 0]), np.argmin(L[:, 0])
    mouth["corner_L"], mouth["corner_R"] = L[il], L[ir]
    hw = (L[il, 0] - L[ir, 0]) / 2
    midl = L[np.abs(L[:, 0] - cx) < 0.003]
    midl = midl[midl[:, 1] < L[:, 1].min() + 0.006]  # front lip surface
    mouth["lip_up"] = midl[np.argmax(midl[:, 2])]
    mouth["lip_lo"] = midl[np.argmin(midl[:, 2])]
    # crease: between what the mouth-open unit drops (lower lip) and what it leaves (upper lip)
    drop = -deltas["expr_mouth-open"][g["lips"], 2]
    low = drop > 0.5 * drop.max()

    def crease_at(x):
        m = np.abs(L[:, 0] - x) < 0.0025
        z = (L[m & ~low, 2].min() + L[m & low, 2].max()) / 2
        y = L[m, 1].min()
        return np.array([x, y, z])

    mouth["crease"] = crease_at(cx)
    mouth["crease_L"], mouth["crease_R"] = crease_at(cx + 0.5 * hw), crease_at(cx - 0.5 * hw)
    mouth["hw"] = hw
    iod = np.linalg.norm(eyes["L"]["c"] - eyes["R"]["c"])
    return common_landmarks(rest, outer, eyes, mouth, iod / 0.08), eyes, mouth


def curve_points(ob) -> np.ndarray:
    """World positions of a hair-curves object's points."""
    a = ob.data.attributes["position"]
    co = np.empty(len(a.data) * 3)
    a.data.foreach_get("vector", co)
    m = np.array(ob.matrix_world)
    return co.reshape(-1, 3) @ m[:3, :3].T + m[:3, 3]


def sculpt_eyes(objs) -> dict:
    """(centre, radius) of the kit eyeballs, by side (L: +x)."""
    out = {}
    for o in objs:
        if o.type == "MESH" and (o.get("charshade") == "ball" or o.name.endswith("_ball")):
            m = np.array(o.matrix_world)
            c = m[:3, 3].copy()
            out["L" if c[0] > 0 else "R"] = {"c": c, "r": float(np.linalg.norm(m[:3, 0])), "obj": o.name}
    if len(out) != 2:
        raise RuntimeError("wrap: the sculpt needs the kit's two eyeballs (charshade real_eyes)")
    return out


def _front_profile(co, m, z0, z1, step=0.0005):
    """Front-most y per z bin (step) of the vertices `m` between z0 and z1: (z, y) with empty bins dropped."""
    zb = np.arange(z0, z1, step)
    zi = np.floor((co[m, 2] - z0) / step).astype(int)
    y = np.full(len(zb), np.nan)
    for i, yy in zip(zi, co[m, 1]):
        if 0 <= i < len(zb) and not (yy >= y[i]):
            y[i] = yy
    ok = ~np.isnan(y)
    return zb[ok] + step / 2, y[ok]


def _groove(z, y, win):
    """Depth of each profile point below the forward-most points within `win` above and below it (the shallower
    side), so a narrow groove between two bulges reads deep and a one-sided step shallow."""
    d = np.zeros(len(z))
    for i in range(len(z)):
        a, b = (z > z[i]) & (z <= z[i] + win), (z < z[i]) & (z >= z[i] - win)
        if a.any() and b.any():
            d[i] = y[i] - max(y[a].min(), y[b].min())
    return d


def profile_mouth(co, outer, cx, nose, s):
    """The mouth from the front profile (5:4:15t): the crease the sharpest groove at the midline between the nose
    and the chin, traced outward per 2 mm column while it stays over 0.3 of its depth at the midline (the corners its ends); the lip
    top and bottom 1.6 times the lip bulges' heights from it. Returns (crease poly, mid x, half width, corner L,
    corner R, lip top, lip bottom) or None."""
    zlo, zhi = nose[2] - 0.065 * s, nose[2] - 0.008 * s
    win = 0.004 * s
    m = outer & (np.abs(co[:, 0] - cx) < 0.0015 * s) & (co[:, 1] < nose[1] + 0.04 * s)
    z, y = _front_profile(co, m, zlo, zhi)
    if len(z) < 20:
        return None
    d = _groove(z, y, win)
    k = int(np.argmax(d))
    if d[k] < 0.001 * s:
        return None
    zc = z[k]
    a, b = (z > zc) & (z <= zc + 0.012 * s), (z < zc) & (z >= zc - 0.015 * s)
    z_up_b, z_lo_b = z[a][np.argmin(y[a])], z[b][np.argmin(y[b])]
    pts = {0.0: (zc, y[k])}
    for sg in (1, -1):
        zp, miss = zc, 0
        for j in range(1, 40):
            xx = sg * j * 0.002 * s
            mc = outer & (np.abs(co[:, 0] - cx - xx) < 0.001 * s) & (co[:, 1] < nose[1] + 0.05 * s)  # (the face only)
            zz, yy = _front_profile(co, mc, zp - 0.006 * s, zp + 0.006 * s)
            dd = _groove(zz, yy, 0.003 * s) if len(zz) >= 8 else np.zeros(0)
            near = np.abs(zz - zp) < 0.002 * s if len(dd) else np.zeros(0, bool)
            if near.any() and dd[near].max() >= 0.3 * d[k]:
                kk = np.flatnonzero(near)[np.argmax(dd[near])]
                zp, miss = zz[kk], 0
                pts[xx] = (zp, yy[kk])
            else:  # (one column of weak groove inside the mouth is skipped; two end it: past the corners the
                # groove fades into the cheek, though cheek folds further out deepen again)
                miss += 1
                if miss >= 2:
                    break
    xs = np.array(sorted(pts))
    if len(xs) < 5:
        return None
    zs = np.array([pts[x][0] for x in xs])
    crease = np.polyfit(xs + cx, zs, 2)
    xl, xr = cx + xs.max(), cx + xs.min()
    mx, hw = (xl + xr) / 2, (xl - xr) / 2
    cL = np.array([xl, pts[xs.max()][1], pts[xs.max()][0]])
    cR = np.array([xr, pts[xs.min()][1], pts[xs.min()][0]])
    def at_z(zz):
        mm = outer & (np.abs(co[:, 0] - mx) < 0.0015 * s) & (np.abs(co[:, 2] - zz) < 0.0006 * s)
        return np.array([mx, co[mm, 1].min() if mm.any() else y[k], zz])
    up = at_z(zc + 1.6 * (z_up_b - zc))
    lo = at_z(zc - 1.6 * (zc - z_lo_b))
    return crease, mx, hw, cL, cR, up, lo


def sculpt_landmarks(hd, co, outer, eyes, dbg: dict, brow_pts=None, bvh=None, p_tail=0.55, lip_find=None):
    rgb = vertex_rgb(hd)
    iod = float(np.linalg.norm(eyes["L"]["c"] - eyes["R"]["c"]))
    s = iod / 0.08
    for sd, e in eyes.items():
        c, r = e["c"], e["r"]
        vis = visible_opening(bvh, c, r)
        dbg[f"eye_visible_samples_{sd}"] = len(vis)
        e["lid"] = opening_lids(c, r, vis)
        e["visible"] = vis
        # brows: darker texels over the eye
        lum = rgb.mean(1)
        reg = outer & (co[:, 2] > c[2] + 0.8 * r) & (co[:, 2] < c[2] + 3.2 * r) & (np.abs(co[:, 0] - c[0]) < 2.4 * r) & (co[:, 1] < c[1] - 0.3 * r)
        bm = reg & (co[:, 2] > c[2] + 1.2 * r) & (lum < 0.85 * np.median(lum[reg]))
        b = co[bm].mean(0) if bm.sum() > 20 else c + np.array([0, -0.6 * r, 2.0 * r])
        if brow_pts is not None:  # brows as geometry (hair curves over the brow)
            side = brow_pts[np.sign(brow_pts[:, 0] - (eyes["L"]["c"][0] + eyes["R"]["c"][0]) / 2) == np.sign(c[0] - (eyes["L"]["c"][0] + eyes["R"]["c"][0]) / 2)]
            if len(side) > 10:
                b = side.mean(0)
        e["brow"] = co[outer][np.argmin(np.linalg.norm(co[outer] - b, axis=1))]
        dbg[f"brow_verts_{sd}"] = int(bm.sum())
    cx = float((eyes["L"]["c"][0] + eyes["R"]["c"][0]) / 2)
    eye_z = float((eyes["L"]["c"][2] + eyes["R"]["c"][2]) / 2)
    # nose tip first (for the lip search window)
    mid = outer & (np.abs(co[:, 0] - cx) < 0.004 * s)
    band = mid & (co[:, 2] < eye_z - 0.01 * s) & (co[:, 2] > eye_z - 0.075 * s)
    nose = co[band][np.argmin(co[band][:, 1])]
    # lips by colour below the nose
    r_, g_ = rgb[:, 0], rgb[:, 1]
    region = outer & (co[:, 2] < nose[2] - 0.006 * s) & (co[:, 2] > nose[2] - 0.065 * s) & (np.abs(co[:, 0] - cx) < 0.035 * s) & (co[:, 1] < nose[1] + 0.035 * s)
    red = (r_ - g_) / (r_ + 1e-4)
    skin = np.median(red[region])
    lips = region & (red > skin + 0.55 * (np.percentile(red[region], 98) - skin))
    # keep the largest blob: lips are the component around the midline
    lp = co[lips]
    keep = np.abs(lp[:, 2] - np.median(lp[np.abs(lp[:, 0] - cx) < 0.006 * s][:, 2])) < 0.016 * s
    lp = lp[keep]
    # a smiling sculpt's lips taper into thin, paler tails up the smile: grown out from the lips over weaker lip
    # colour (connected, within a wider window), so the corners land on the tails' tips (MPFB's lip corners left
    # short of them, the tails stay as lip-coloured skin that no mouth key moves)
    wide = outer & (co[:, 2] < nose[2] - 0.006 * s) & (co[:, 2] > nose[2] - 0.065 * s) & (np.abs(co[:, 0] - cx) < 0.06 * s) & (co[:, 1] < nose[1] + 0.055 * s)
    loose = np.flatnonzero(wide & (red > skin + p_tail * (np.percentile(red[region], 98) - skin)))
    if len(loose) and p_tail < 0.55:
        kdt = KDTree(len(loose))
        for j, i in enumerate(loose):
            kdt.insert(co[i], j)
        kdt.balance()
        seen = np.zeros(len(loose), bool)
        kds = KDTree(len(lp))
        for j, q in enumerate(lp):
            kds.insert(q, j)
        kds.balance()
        front = [j for j, i in enumerate(loose) if kds.find(co[i])[2] < 0.0008 * s]
        seen[front] = True
        while front:
            nxt = []
            for j in front:
                for _, k2, _ in kdt.find_range(co[loose[j]], 0.0012 * s):
                    if not seen[k2]:
                        seen[k2] = True
                        nxt.append(k2)
            front = nxt
        lips = lips.copy()
        lips[loose[seen]] = True
        lp = np.concatenate([lp, co[loose[seen]]])
        dbg["lip_tail_verts"] = [int(seen.sum()), round(float(np.abs(co[loose[seen], 0] - cx).max()), 4) if seen.any() else 0]
    dbg["lip_verts"] = int(len(lp))
    xl, xr = np.percentile(lp[:, 0], 99.5), np.percentile(lp[:, 0], 0.5)
    hw = (xl - xr) / 2
    mx = (xl + xr) / 2
    mouth = {"hw": hw}
    cl = lp[lp[:, 0] > xl - 0.0015 * s]
    cr = lp[lp[:, 0] < xr + 0.0015 * s]
    mouth["corner_L"] = cl.mean(0)
    mouth["corner_R"] = cr.mean(0)
    dbg["mouth_corners"] = [np.round(mouth["corner_L"], 4).tolist(), np.round(mouth["corner_R"], 4).tolist(), round(float(cx), 4), round(float(s), 3)]
    dbg["lip_x_range"] = [round(float(lp[:, 0].min()), 4), round(float(lp[:, 0].max()), 4)]
    mm = lp[np.abs(lp[:, 0] - mx) < 0.003 * s]
    mouth["lip_up"] = mm[np.argmax(mm[:, 2])]
    mouth["lip_lo"] = mm[np.argmin(mm[:, 2])]
    # crease: per x, the most recessed point of the front profile between the lip top and bottom (quadratic fit)
    z0, z1 = mouth["lip_lo"][2], mouth["lip_up"][2]
    xs, zs = [], []
    for xb in np.linspace(mx - 0.85 * hw, mx + 0.85 * hw, 17):
        m = outer & (np.abs(co[:, 0] - xb) < 0.001 * s) & (co[:, 2] > z0 - 0.002 * s) & (co[:, 2] < z1 + 0.002 * s)
        if m.sum() < 8:
            continue
        zb = np.arange(z0, z1, 0.0005)
        prof = []
        for zz in zb:
            mz = m & (np.abs(co[:, 2] - zz) < 0.0004)
            if mz.any():
                prof.append((zz, co[mz, 1].min()))
        prof = np.array(prof)
        if len(prof) < 5:
            continue
        k = int(np.argmax(prof[:, 1]))
        if 0 < k < len(prof) - 1:
            xs.append(xb)
            zs.append(prof[k, 0])
    if len(xs) >= 5:
        crease = np.polyfit(xs, zs, 2)
    else:
        crease = np.array([0.0, 0.0, (z0 + z1) / 2])
    dbg["crease_fit"] = [len(xs), crease.tolist()]

    def crease_pt(x):
        z = float(np.polyval(crease, x))
        m = outer & (np.abs(co[:, 0] - x) < 0.0012 * s) & (np.abs(co[:, 2] - z) < 0.0015 * s)
        y = co[m, 1].min() if m.any() else nose[1] + 0.02
        return np.array([x, y, z])

    if lip_find == "profile":  # the mouth from the shape (5:4:15t): lips painted barely redder than the skin under
        # a moustache's redder stubble put the colour finder's mouth in the moustache
        pr = profile_mouth(co, outer, cx, nose, s)
        if pr is not None:
            crease, mx, hw, mouth["corner_L"], mouth["corner_R"], mouth["lip_up"], mouth["lip_lo"] = pr
            mouth["hw"] = hw
            dbg["profile_mouth"] = {"crease": [round(float(v), 6) for v in crease], "mx": round(float(mx), 4), "hw": round(float(hw), 4),
                                    "lip_up": round(float(mouth["lip_up"][2]), 4), "lip_lo": round(float(mouth["lip_lo"][2]), 4),
                                    "corners": [np.round(mouth["corner_L"], 4).tolist(), np.round(mouth["corner_R"], 4).tolist()]}
    mouth["crease"] = crease_pt(mx)
    mouth["crease_L"], mouth["crease_R"] = crease_pt(mx + 0.5 * hw), crease_pt(mx - 0.5 * hw)
    mouth["crease_poly"] = crease
    lm = common_landmarks(co, outer, eyes, mouth, s)
    return lm, mouth, lips


# --------------------------------------------------------------------------- MPFB head


def mpfb_head(dbg, arkit=False):
    from . import blender_built as BB

    HS, TS, LS = BB.load_mpfb()
    h, arm, g, _ = BB.build_body(HS, TS, LS, dict(BB.DEFAULTS))
    ak_names = []
    if arkit:  # the 52 ARKit targets (faceunits01) beside the bundled face units (5:4:15g)
        from . import blender_arkit as BA

        ak_names = BA.load_units(h)
    K = {}
    for kb in h.data.shape_keys.key_blocks:
        a = np.empty(len(kb.data) * 3)
        kb.data.foreach_get("co", a)
        K[kb.name] = a.reshape(-1, 3)
    basis, rest = K["Basis"], K["dma_stylise"]
    # face units in the stylised shape: each unit's absolute shape goes through the same stylisation (its eye
    # sockets are scaled 1.45, so a raw closure delta would close only two thirds of the opening)
    edges_h = BB.edges_of(h.data)
    pst = dict(BB.DEFAULTS)
    deltas = {k: BB.stylise(v, g, edges_h, pst) - rest for k, v in K.items() if k.startswith("expr_")}
    eye_turns = {}
    if ak_names:
        deltas.update(BA.unit_deltas(K, ak_names, g, lambda v: BB.stylise(v, g, edges_h, pst), rest))
        eye_turns = BA.eye_turns(K, ak_names, g)
    body = np.zeros(len(rest), bool)
    body[g["body"]] = True
    # outer surface: body vertices visible along their normal (not inside the mouth, nostrils or sockets)
    polys = [tuple(p.vertices) for p in h.data.polygons if all(body[v] for v in p.vertices)]
    bvh = BVHTree.FromPolygons([Vector(c) for c in rest], polys)
    lips_c = rest[g["lips"]]
    lip_front = lips_c[:, 1].min()
    mouth_box = body & (np.abs(rest[:, 0]) < lips_c[:, 0].max() + 0.004) & (rest[:, 2] > lips_c[:, 2].min() - 0.012) & (rest[:, 2] < lips_c[:, 2].max() + 0.006) & (rest[:, 1] > lip_front - 0.002) & (rest[:, 1] < lip_front + 0.06)
    occl = np.zeros(len(rest), bool)
    for i in np.flatnonzero(mouth_box):
        hit = bvh.ray_cast(Vector(rest[i]) + Vector((0, -0.0006, 0)), Vector((0, -1, 0)), 0.08)
        occl[i] = hit[0] is not None
    seed = mouth_box & occl
    # grow into the whole mouth bag: vertices hidden from the front whose normal ray hits the head again
    me_r = h.data.copy()
    me_r.vertices.foreach_set("co", rest.ravel())
    me_r.update()
    nr = np.empty(len(rest) * 3)
    me_r.vertex_normals.foreach_get("vector", nr)
    nr = nr.reshape(-1, 3)
    bpy.data.meshes.remove(me_r)
    cand = np.zeros(len(rest), bool)
    head_z = rest[g["lips"]][:, 2].min() - 0.06
    for i in np.flatnonzero(body & (rest[:, 2] > head_z) & ~seed):
        o = Vector(rest[i])
        if bvh.ray_cast(o + Vector((0, -0.0006, 0)), Vector((0, -1, 0)), 0.15)[0] is None:
            continue
        n = Vector(nr[i])
        if bvh.ray_cast(o + n * 0.0006, n, 0.08)[0] is not None:
            cand[i] = True
    edges0 = edges_of(h.data)
    interior = seed.copy()
    while True:
        nb = np.zeros(len(rest), bool)
        nb[edges0[interior[edges0[:, 0]], 1]] = True
        nb[edges0[interior[edges0[:, 1]], 0]] = True
        new = nb & cand & ~interior
        if not new.any():
            break
        interior |= new
    # nostrils: the hidden cavities around the nose tip keep their shape (wrapped flat they crumple and bake dark)
    lz = rest[g["lips"]][:, 2].max()
    nm_ = body & (np.abs(rest[:, 0]) < 0.004) & (rest[:, 2] > lz) & (rest[:, 2] < lz + 0.05)
    nose_tip = rest[nm_][np.argmin(rest[nm_][:, 1])]
    near_nose = body & ~interior & (np.linalg.norm(rest - nose_tip, axis=1) < 0.03)
    nostril = np.zeros(len(rest), bool)
    for i in np.flatnonzero(near_nose):
        n = Vector(nr[i])
        nostril[i] = bvh.ray_cast(Vector(rest[i]) + n * 0.0004, n, 0.02)[0] is not None
    outer = body & ~interior
    lm, eyes, mouth = mpfb_landmarks(rest, g, deltas, outer)
    teeth = {k: rest[g[f"helper-{k}"]] for k in ("upper-teeth", "lower-teeth", "tongue")}
    teeth_keys = {k: deltas[k][g["helper-lower-teeth"]] for k in deltas}
    tongue_keys = {k: deltas[k][g["helper-tongue"]] for k in deltas if k.startswith("fu_")}
    lipm = np.zeros(len(rest))
    lipm[g["lips"]] = 1.0
    dbg["mpfb_eye_r"] = [eyes["L"]["r"], eyes["R"]["r"]]
    dbg["mpfb_interior_verts"] = int(interior.sum())
    dbg["mpfb_nostril_verts"] = int(nostril.sum())
    # the head: outer body vertices above a neck cut (set by the caller through `cut_z`)
    return {"h": h, "arm": arm, "rest": rest, "deltas": deltas, "body": body, "interior": interior, "outer": outer, "lm": lm, "eyes": eyes,
            "mouth": mouth, "nostril": nostril, "teeth": teeth, "teeth_keys": teeth_keys, "lips": lipm,
            "tongue_keys": tongue_keys, "arkit": ak_names, "eye_turns": eye_turns}


def head_mesh(M, cut_z):
    """A new mesh object of MPFB's head (body faces fully above `cut_z`) with UVs and the lips/interior groups."""
    h = M["h"]
    keep = M["body"] & (M["rest"][:, 2] > cut_z)
    me = h.data
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers.active.data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    faces, fuv = [], []
    for p in me.polygons:
        vs = list(p.vertices)
        if all(keep[v] for v in vs):
            faces.append(vs)
            fuv.append(uv[p.loop_start : p.loop_start + p.loop_total])
    used = np.unique(np.concatenate([np.array(f) for f in faces]))
    remap = -np.ones(len(keep), int)
    remap[used] = np.arange(len(used))
    nm = bpy.data.meshes.new("wrap_head")
    nm.from_pydata(M["rest"][used].tolist(), [], [[int(remap[v]) for v in f] for f in faces])
    uvl = nm.uv_layers.new(name="UVMap")
    flat = np.concatenate(fuv)
    # the head's islands fill the whole map (the body's atlas leaves most of it to other parts)
    lo, hi = flat.min(0), flat.max(0)
    span = (hi - lo).max()
    flat = (flat - lo) / span * 0.98 + 0.01
    uvl.data.foreach_set("uv", flat.ravel())
    ob = bpy.data.objects.new("wrap_head", nm)
    bpy.context.scene.collection.objects.link(ob)
    for gname, arr in (("wrap_lips", M["lips"]), ("wrap_interior", M["interior"].astype(float)), ("wrap_nostril", M["nostril"].astype(float))):
        vg = ob.vertex_groups.new(name=gname)
        sel = np.flatnonzero(arr[used] > 0)
        vg.add(sel.tolist(), 1.0, "REPLACE")
    for p in nm.polygons:
        p.use_smooth = True
    return ob, used


def subdivide_sets(ob, sets: dict[str, np.ndarray]):
    """One Catmull-Clark step evaluated for each coordinate set (same topology): returns the subdivided mesh
    (built from the first set, with UVs and vertex groups) and each set's subdivided coordinates."""
    mod = ob.modifiers.new("wrap_ss", "SUBSURF")
    mod.levels = mod.render_levels = 1
    out, mesh = {}, None
    for i, (k, co) in enumerate(sets.items()):
        ob.data.vertices.foreach_set("co", co.ravel())
        ob.data.update()
        bpy.context.view_layer.update()
        dg = bpy.context.evaluated_depsgraph_get()
        ev = ob.evaluated_get(dg)
        if i == 0:
            mesh = bpy.data.meshes.new_from_object(ev, preserve_all_data_layers=True, depsgraph=dg)
            a = np.empty(len(mesh.vertices) * 3)
            mesh.vertices.foreach_get("co", a)
        else:
            tm = ev.to_mesh()
            a = np.empty(len(tm.vertices) * 3)
            tm.vertices.foreach_get("co", a)
            ev.to_mesh_clear()
        out[k] = a.reshape(-1, 3)
    ob.modifiers.remove(mod)
    return mesh, out


def group_weights(ob, mesh, name) -> np.ndarray:
    gi = ob.vertex_groups[name].index
    w = np.zeros(len(mesh.vertices))
    for v in mesh.vertices:
        for gg in v.groups:
            if gg.group == gi:
                w[v.index] = gg.weight
    return w


# --------------------------------------------------------------------------- materials / bake


def emit_copy(mat, input_name):
    """A copy of a material whose surface is emission of what fed its Principled BSDF's `input_name` (texture,
    mixes, attributes and all), so selected-to-active EMIT bakes that input exactly."""
    m = mat.copy()
    nt = m.node_tree
    bsdf = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL" and n.is_active_output) if any(n.type == "OUTPUT_MATERIAL" for n in nt.nodes) else nt.nodes.new("ShaderNodeOutputMaterial")
    em = nt.nodes.new("ShaderNodeEmission")
    if bsdf is not None:
        sock = bsdf.inputs[input_name]
        if sock.links:
            nt.links.new(sock.links[0].from_socket, em.inputs["Color"])
        else:
            v = sock.default_value
            em.inputs["Color"].default_value = (*v[:3], 1) if hasattr(v, "__len__") else (v, v, v, 1)
    for lk in list(out.inputs["Surface"].links):
        nt.links.remove(lk)
    nt.links.new(em.outputs[0], out.inputs["Surface"])
    return m


def emit_material(img, channel=None):
    m = bpy.data.materials.new("wrap_bake_src")
    m.use_nodes = True
    nt = m.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    tex = nt.nodes.new("ShaderNodeTexImage")
    tex.image = img
    em = nt.nodes.new("ShaderNodeEmission")
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    if channel is None:
        nt.links.new(tex.outputs["Color"], em.inputs["Color"])
    else:
        sep = nt.nodes.new("ShaderNodeSeparateColor")
        nt.links.new(tex.outputs["Color"], sep.inputs[0])
        nt.links.new(sep.outputs[channel], em.inputs["Color"])
    nt.links.new(em.outputs[0], out.inputs[0])
    return m


def bake(target, source, kind: str, size: int, p: dict, colorspace="sRGB"):
    from ..cache import gpu_lock

    img = bpy.data.images.new(f"wrap_{kind.lower()}", size, size, alpha=False, float_buffer=False)
    img.colorspace_settings.name = colorspace
    m = target.data.materials[0]
    nodes = m.node_tree.nodes
    tn = nodes.new("ShaderNodeTexImage")
    tn.image = img
    nodes.active = tn
    for o in bpy.context.view_layer.objects:
        o.select_set(False)
    source.select_set(True)
    target.select_set(True)
    bpy.context.view_layer.objects.active = target
    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    sc.cycles.device = "CPU"
    sc.cycles.samples = 4 if kind == "NORMAL" else 1
    bk = sc.render.bake
    bk.use_selected_to_active = True
    bk.use_cage = False
    bk.cage_extrusion = p["cage"]
    bk.max_ray_distance = p["ray"]
    bk.margin = 16
    bk.normal_space = "TANGENT"
    if kind == "EMIT":
        sc.cycles.bake_type = "EMIT"
    with gpu_lock():
        bpy.ops.object.bake(type=kind)
    nodes.remove(tn)
    img.pack()
    return img


def clamp_normals(img, zmin: float) -> int:
    """Tangent-space normals tilted past `zmin` (the sculpt's relief seen from a surface that is not quite on it, at
    the inner brows, nostrils and lid creases) are tilted back to it: past it they shade black."""
    w, h = img.size
    px = np.empty(w * h * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(-1, 4)
    n = px[:, :3] * 2 - 1
    bad = n[:, 2] < zmin
    xy = n[bad, :2]
    L = np.linalg.norm(xy, axis=1, keepdims=True)
    n[bad, :2] = xy / np.maximum(L, 1e-6) * math.sqrt(1 - zmin * zmin)
    n[bad, 2] = zmin
    px[:, :3] = (n + 1) / 2
    img.pixels.foreach_set(px.ravel())
    img.update()
    img.pack()
    return int(bad.sum())


def vertex_uv_colour(me, img) -> np.ndarray:
    """Per-vertex colour of `img` (as stored) at each vertex's UV."""
    w_, h_ = img.size
    px = np.empty(w_ * h_ * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h_, w_, 4)
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers["UVMap"].data.foreach_get("uv", uv)
    vi = np.empty(len(me.loops), int)
    me.loops.foreach_get("vertex_index", vi)
    vuv = np.zeros((len(me.vertices), 2))
    vuv[vi] = uv.reshape(-1, 2)
    xs = np.clip(vuv[:, 0] * (w_ - 1), 0, w_ - 1).astype(int)
    ys = np.clip(vuv[:, 1] * (h_ - 1), 0, h_ - 1).astype(int)
    return px[ys, xs, :3]


def nostril_cover(me, w_nos, col_img, w_lips, plain_from=None):
    """The nostril membranes bake the sculpt's nostril holes as crumpled dark outlines: they and a ring around them
    take a soft, darkened copy of the nose skin around them instead. Returns a smoothed mask and that colour (linear)."""
    edges = edges_of(me)
    m = (w_nos > 0.5).astype(float)
    grown = laplacian(m[:, None], edges, np.ones(len(m)), 3)[:, 0] > 0.02
    ring = laplacian(grown.astype(float)[:, None], edges, np.ones(len(m)), 4)[:, 0] > 0.02
    ring &= ~grown & (w_lips < 0.05)
    vc = vertex_uv_colour(me, col_img)
    c = np.median(vc[ring], axis=0) if ring.sum() > 5 else np.array([0.75, 0.45, 0.35])
    c = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4) * np.array([0.42, 0.3, 0.3])
    mask = laplacian(grown.astype(float)[:, None], edges, np.ones(len(m)), 3)[:, 0]
    # the nose skin around the nostrils bakes the sculpt's nostril shading in ragged stains (the wrap's nostril
    # wings are MPFB's, not on the sculpt's: their rays land in its nostril holes): it takes the plain nose colour
    P = np.array([v.co for v in me.vertices])
    kd = KDTree(int(grown.sum()))
    for j, i in enumerate(np.flatnonzero(grown)):
        kd.insert(P[i], j)
    kd.balance()
    dn = np.array([kd.find(q)[2] for q in P])
    far = (dn > 0.01) & (dn < 0.015) & (w_lips < 0.05)  # the plain nose skin, clear of the nostrils' shading
    if plain_from == "bridge":  # 5:4:15u: only the nose's own skin above the nostrils (the ring at their height
        # reached the cheeks' blush and painted the nose tip blush-red)
        far &= (P[:, 2] > P[grown, 2].max() + 0.004) & (np.abs(P[:, 0] - P[grown, 0].mean()) < 0.012)
    # (masking only the stained vertices left ragged edges: the whole surround takes it, fading from 7 to 12 mm)
    sm = (1 - smoothstep((dn - 0.007) / 0.005)) * (w_lips < 0.05)
    sm = laplacian(sm[:, None], edges, np.ones(len(m)), 2)[:, 0]
    pc = np.median(vc[far], axis=0) if far.sum() > 5 else np.array([0.79, 0.5, 0.4])
    plain = np.where(pc <= 0.04045, pc / 12.92, ((pc + 0.055) / 1.055) ** 2.4)
    return np.clip(mask * 1.5, 0, 1), c, np.clip(sm * 1.5, 0, 1), plain


def lid_paint(me, P, eyes, col_img, w):
    """The sculpt's painted eye white baked onto the lid skin around the opening (its painted eye was larger than
    the kit's carved one): a smoothed per-vertex mask; it takes the closed lid's colour always."""
    near = np.zeros(len(P), bool)
    for e in eyes.values():
        near |= np.linalg.norm(P - e["c"], axis=1) < 1.8 * e["r"]
    vc = vertex_uv_colour(me, col_img)
    white = near & (vc.min(1) > 0.5) & (vc.max(1) - vc.min(1) < 0.3) & (w > 0.05)
    for e in eyes.values():  # never over the eyeball's own opening
        white &= np.linalg.norm(P - e["c"], axis=1) > 1.02 * e["r"]
    stat = laplacian(white.astype(float)[:, None], edges_of(me), np.ones(len(P)), 2)[:, 0]
    return np.clip(stat * 2.5, 0, 1)

def teeth_closed(col_img, me, near: np.ndarray, TC: dict):
    """A copy of the colour bake with a grinning sculpt's teeth paint filled in (5:4:7k): texels of faces near the
    lips (`near` per vertex) that are bright and unsaturated (`lum`, `sat`, display values), grown by `grow` px,
    are filled from the texels round them by repeated averaging, times `tone`."""
    from PIL import Image as PImage, ImageDraw

    w_, h_ = col_img.size
    px = np.empty(w_ * h_ * 4, dtype=np.float32)
    col_img.pixels.foreach_get(px)
    px = px.reshape(h_, w_, 4)
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers["UVMap"].data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    region = PImage.new("L", (w_, h_), 0)
    dr = ImageDraw.Draw(region)
    for pl in me.polygons:
        if near[list(pl.vertices)].any():
            dr.polygon([(uv[li, 0] * (w_ - 1), uv[li, 1] * (h_ - 1)) for li in pl.loop_indices], fill=255)
    reg = np.asarray(region) > 0
    rgb = px[..., :3]
    mx_, mn_ = rgb.max(2), rgb.min(2)
    sat = (mx_ - mn_) / np.maximum(mx_, 1e-6)
    m = reg & (rgb.mean(2) > TC.get("lum", 0.6)) & (sat < TC.get("sat", 0.33))
    for _ in range(int(TC.get("grow", 2))):
        g = m.copy()
        g[1:] |= m[:-1]
        g[:-1] |= m[1:]
        g[:, 1:] |= m[:, :-1]
        g[:, :-1] |= m[:, 1:]
        m = g & reg
    out = px.copy()
    if m.any():
        ys, xs = np.nonzero(m)
        y0, y1 = max(ys.min() - 8, 0), min(ys.max() + 9, h_)
        x0, x1 = max(xs.min() - 8, 0), min(xs.max() + 9, w_)
        c = out[y0:y1, x0:x1, :3].copy()
        mm = m[y0:y1, x0:x1]
        ring = ~mm
        c[mm] = np.median(c[ring & reg[y0:y1, x0:x1]], axis=0) if (ring & reg[y0:y1, x0:x1]).any() else c[ring].mean(0)
        for _ in range(int(TC.get("iters", 600))):
            avg = (np.roll(c, 1, 0) + np.roll(c, -1, 0) + np.roll(c, 1, 1) + np.roll(c, -1, 1)) / 4
            c[mm] = avg[mm]
        out[y0:y1, x0:x1, :3] = np.where(mm[..., None], c * TC.get("tone", 1.0), c)
    img = bpy.data.images.new("wrap_color_closed", w_, h_, alpha=False, float_buffer=col_img.is_float)
    img.colorspace_settings.name = col_img.colorspace_settings.name
    img.pixels.foreach_set(out.ravel())
    img.pack()
    return img, int(m.sum())


def _strand_roots(cv):
    """(points, offsets) of a hair-curves object, world space."""
    pts = curve_points(cv)
    off = np.empty(len(cv.data.curves) + 1, int)
    cv.data.curve_offset_data.foreach_get("value", off)
    return pts, off


_WDBG: dict = {}


def wedge_weight(P, edges, w_lips, poly, beard_ob, W: dict, w_int=None) -> np.ndarray:
    """Per vertex, the bare wedge under a grinning sculpt's lower lip (5:4:7k): skin below the lips' meeting line,
    within `reach` of the lower lip, off the mouth's inside, where the beard's root density (within 3 mm) is under
    `gap` times the beard's own (its 90th percentile over the skin within 60 mm of the lips; the source's beard
    leaves out its lips and a wide band under them, so the nearest root alone does not find it)."""
    low = (w_lips > 0.5) & (P[:, 2] < np.polyval(poly, P[:, 0]))
    if not low.any() or beard_ob is None:
        return np.zeros(len(P))
    kd = KDTree(int(low.sum()))
    for j, i in enumerate(np.flatnonzero(low)):
        kd.insert(P[i], j)
    kd.balance()
    dl = np.array([kd.find(c)[2] for c in P])
    pts, off = _strand_roots(beard_ob)
    roots = pts[off[:-1]]
    kr = KDTree(len(roots))
    for j, c in enumerate(roots):
        kr.insert(c, j)
    kr.balance()
    cand = np.flatnonzero(dl < 0.06)
    cnt = np.zeros(len(P))
    cnt[cand] = [len(kr.find_range(P[i], 0.003)) for i in cand]
    ref = max(float(np.percentile(cnt[cand], 90)), 1.0)
    g0, g1 = W.get("gap", (0.15, 0.5))
    below = P[:, 2] < np.polyval(poly, P[:, 0])
    w = (1 - smoothstep((cnt / ref - g0) / (g1 - g0))) * (1 - smoothstep(dl / float(W.get("reach", 0.03))))
    w = w * below * (w_lips < 0.5) * (dl < 0.06)
    if w_int is not None:
        w = w * (w_int < 0.5)
    _WDBG.update(low=int(low.sum()), ref=ref, bare=int((below & (dl < float(W.get("reach", 0.03))) & (cnt / ref < g0)).sum()))
    return np.clip(laplacian(w[:, None], edges, np.ones(len(P)), int(W.get("smooth", 6)))[:, 0], 0, 1)


def _tex_at(bvh, q, P, lt, ll, uv, src, w_, h_):
    """The texel of image pixels `src` at the skin point nearest `q` (via its triangle's UVs), or None."""
    loc, _, ti, _ = bvh.find_nearest(Vector(q))
    if loc is None:
        return None
    a_, b_, c_ = P[lt[ti]]
    e0, e1, e2 = b_ - a_, c_ - a_, np.array(loc) - a_
    d00, d01, d11, d20, d21 = e0 @ e0, e0 @ e1, e1 @ e1, e2 @ e0, e2 @ e1
    dd = d00 * d11 - d01 * d01 or 1e-12
    s1 = (d11 * d20 - d01 * d21) / dd
    s2 = (d00 * d21 - d01 * d20) / dd
    su = (1 - s1 - s2) * uv[ll[ti, 0]] + s1 * uv[ll[ti, 1]] + s2 * uv[ll[ti, 2]]
    sx, sy = int(round(np.clip(su[0], 0, w_ - 1))), int(round(np.clip(su[1], 0, h_ - 1)))
    return src[sy, sx, :3]


def wedge_stubble(img, me, P, ww, W: dict) -> int:
    """Stubble paint onto the wedge (weight `ww`) of a texture copy, in place: each texel takes the texel of the
    chin straight below it (the wedge's height at that x plus `shift` down, nearest point on the skin), mixed by
    the wedge weight. Returns the texels painted."""
    w_, h_ = img.size
    px = np.empty(w_ * h_ * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(h_, w_, 4)
    src = px.copy()
    me.calc_loop_triangles()
    lt = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("vertices", lt)
    lt = lt.reshape(-1, 3)
    ll = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("loops", ll)
    ll = ll.reshape(-1, 3)
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers["UVMap"].data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2) * np.array([w_ - 1, h_ - 1])
    bvh = bvh_of(P, lt)
    wv = ww > 0.5
    if not wv.any():
        return 0
    side = W.get("sample", "below") == "side"
    xc = float(np.median(P[wv, 0]))
    D = float(np.abs(P[wv, 0] - xc).max()) + float(W.get("side_margin", 0.006))
    if side:  # the texture's step per metre across the face there (a plane fit of vertex UVs over the wedge and round
        # it): the stubble beside is copied by a plain shift in the image, so it keeps its grain (a nearest-point
        # lookup from beside the wedge smeared it into streaks where the face turns away)
        vu = np.zeros((len(P), 2))
        cnt_ = np.zeros(len(P))
        lv = np.empty(len(me.loops), int)
        me.loops.foreach_get("vertex_index", lv)
        np.add.at(vu, lv, uv)
        np.add.at(cnt_, lv, 1)
        vu /= np.maximum(cnt_, 1)[:, None]
        rg = ww > 0.05
        A_ = np.c_[P[rg, 0], P[rg, 2], np.ones(int(rg.sum()))]
        cf = np.linalg.lstsq(A_, vu[rg], rcond=None)[0]
        dpx = cf[0] * D  # image pixels (u, v) for D metres along x
    xb = np.linspace(P[wv, 0].min(), P[wv, 0].max(), 15)
    hb = np.array([np.ptp(P[wv & (np.abs(P[:, 0] - x) < 0.004), 2]) if (wv & (np.abs(P[:, 0] - x) < 0.004)).sum() > 1 else 0.0 for x in xb])
    done = np.zeros((h_, w_), bool)
    n = 0
    for t in np.flatnonzero(ww[lt].max(1) > 0.01):
        q = uv[ll[t]]
        x0, x1 = int(np.floor(q[:, 0].min())), int(np.ceil(q[:, 0].max()))
        y0, y1 = int(np.floor(q[:, 1].min())), int(np.ceil(q[:, 1].max()))
        gx, gy = np.meshgrid(np.arange(max(x0, 0), min(x1, w_ - 1) + 1), np.arange(max(y0, 0), min(y1, h_ - 1) + 1))
        gx, gy = gx.ravel(), gy.ravel()
        v0, v1 = q[1] - q[0], q[2] - q[0]
        den = v0[0] * v1[1] - v1[0] * v0[1]
        if abs(den) < 1e-9:
            continue
        dx, dy = gx - q[0, 0], gy - q[0, 1]
        b1 = (dx * v1[1] - v1[0] * dy) / den
        b2 = (v0[0] * dy - dx * v0[1]) / den
        b0 = 1 - b1 - b2
        ins = (b0 > -1e-3) & (b1 > -1e-3) & (b2 > -1e-3)
        ins &= ~done[gy, gx]
        if not ins.any():
            continue
        bc = np.stack([b0, b1, b2], 1)[ins]
        pos = bc @ P[lt[t]]
        wt = bc @ ww[lt[t]]
        for (xx, yy), p_, w0 in zip(zip(gx[ins], gy[ins]), pos, wt):
            if w0 < 0.01:
                continue
            if side:  # from the stubbled skin beside the wedge, each half from its own side, crossfaded at the middle
                t_ = smoothstep((p_[0] - xc) / 0.008 + 0.5)
                cs_ = np.zeros(3)
                for sg, wq in ((-1, 1 - t_), (1, t_)):
                    sx = int(round(np.clip(xx + sg * dpx[0], 0, w_ - 1)))
                    sy = int(round(np.clip(yy + sg * dpx[1], 0, h_ - 1)))
                    cs_ += src[sy, sx, :3] * wq
                w1 = min(1.0, w0 * float(W.get("boost", 1.0)))  # the weight's smoothed fringe kept the pale skin
                px[yy, xx, :3] = px[yy, xx, :3] * (1 - w1) + cs_ * w1
                done[yy, xx] = True
                n += 1
                continue
            else:  # from the chin straight below
                qs = [(p_ - np.array([0.0, 0.0, float(np.interp(p_[0], xb, hb)) + float(W.get("shift", 0.004))]), 1.0)]
            cs_ = np.zeros(3)
            for tq, wq in qs:
                if wq < 1e-3:
                    continue
                c_s = _tex_at(bvh, tq, P, lt, ll, uv, src, w_, h_)
                if c_s is None:
                    break
                cs_ += c_s * wq
            else:
                px[yy, xx, :3] = px[yy, xx, :3] * (1 - w0) + cs_ * w0
            done[yy, xx] = True
            n += 1
    img.pixels.foreach_set(px.ravel())
    img.pack()
    return n


def wedge_strands(beard_ob, P, me, ww, W: dict):
    """Short beard strands like the source's on the wedge (weight `ww`), at `density` times the chin's root density
    next to it; each point's offset from its root is kept (`wrap_off`) so they can grow in (see _grow_group)."""
    rng = np.random.default_rng(int(W.get("seed", 91)))
    pts, off = _strand_roots(beard_ob)
    n_per = np.diff(off)
    roots = pts[off[:-1]]
    me.calc_loop_triangles()
    lt = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("vertices", lt)
    lt = lt.reshape(-1, 3)
    a, b, c = P[lt[:, 0]], P[lt[:, 1]], P[lt[:, 2]]
    cr = np.cross(b - a, c - a)
    ar = np.linalg.norm(cr, axis=1) / 2
    # the chin's root density next to the wedge (skin within 4 to 12 mm of it, outside it)
    kr = KDTree(len(roots))
    for j, q in enumerate(roots):
        kr.insert(q, j)
    kr.balance()
    wv = np.flatnonzero(ww > 0.5)
    if not len(wv):
        return None, 0
    kw = KDTree(len(wv))
    for j, i in enumerate(wv):
        kw.insert(P[i], j)
    kw.balance()
    dw = np.array([kw.find(q)[2] for q in P])
    ring = np.flatnonzero((dw > 0.004) & (dw < 0.012) & (ww < 0.05) & (P[:, 1] < P[wv, 1].max() + 0.004))
    r_ = 0.003
    dens = float(np.median([len(kr.find_range(P[i], r_)) for i in ring])) / (np.pi * r_ * r_) if len(ring) else 0.0
    tw = ww[lt].mean(1)
    area = ar * tw
    n = int(dens * float(area.sum()) * float(W.get("density", 1.0)))
    if n < 10:
        return None, n
    idx = rng.choice(len(lt), size=n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    f = u + v > 1
    u[f], v[f] = 1 - u[f], 1 - v[f]
    pr = a[idx] + (b[idx] - a[idx]) * u[:, None] + (c[idx] - a[idx]) * v[:, None]
    nrm = cr[idx] / np.maximum(np.linalg.norm(cr[idx], axis=1)[:, None], 1e-12)
    nrm *= np.where(nrm[:, 1:2] > 0, -1.0, 1.0)  # outward: the face looks toward -y
    lens = np.array([np.linalg.norm(np.diff(pts[o0 : o0 + k], axis=0), axis=1).sum() for o0, k in zip(off[:-1], n_per)])
    L = rng.choice(lens, size=n)[:, None]
    d = nrm * 0.15 + np.array([0, 0, -1.0]) * 0.8 + rng.normal(0, 0.25, (n, 3))
    d -= nrm * (d * nrm).sum(1, keepdims=True) * 0.8
    d /= np.linalg.norm(d, axis=1)[:, None]
    q3 = np.stack([pr - nrm * 0.0003, pr + d * L * 0.5 + nrm * L * 0.12, pr + d * L], 1)
    ra = beard_ob.data.attributes["radius"]
    rv = np.empty(len(ra.data))
    ra.data.foreach_get("value", rv)
    k0 = int(n_per[0])
    prof = np.median(rv[: k0 * min(2000, len(n_per))].reshape(-1, k0), axis=0) if np.all(n_per == k0) else np.array([5e-05, 3e-05, 1.5e-05])
    cv = bpy.data.hair_curves.new("beard_wedge")
    cv.add_curves([3] * n)
    cv.position_data.foreach_set("vector", q3.astype(np.float32).ravel())
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    rad.data.foreach_set("value", np.tile(prof[:3], n).astype(np.float32))
    oa = cv.attributes.new("wrap_off", "FLOAT_VECTOR", "POINT")
    oa.data.foreach_set("vector", (q3 - q3[:, :1]).astype(np.float32).ravel())
    for m in beard_ob.data.materials:
        cv.materials.append(m)
    ob = bpy.data.objects.new("beard_wedge", cv)
    bpy.context.scene.collection.objects.link(ob)
    return ob, n


def _grow_group():
    """Strands grown in by a factor (0: drawn into their roots and no width), from their `wrap_off`; the factor is the
    Value node `grow` (a driver on a modifier input does not evaluate here)."""
    ng = bpy.data.node_groups.new("wrap_grow", "GeometryNodeTree")
    ng.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    ng.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    N, Lk = ng.nodes, ng.links
    gi, go = N.new("NodeGroupInput"), N.new("NodeGroupOutput")
    off = N.new("GeometryNodeInputNamedAttribute")
    off.data_type = "FLOAT_VECTOR"
    off.inputs["Name"].default_value = "wrap_off"
    cl = N.new("ShaderNodeMath")
    cl.operation = "MINIMUM"
    cl.use_clamp = True
    cl.inputs[1].default_value = 1.0
    fv = N.new("ShaderNodeValue")
    fv.name = "grow"
    fv.outputs[0].default_value = 1.0
    Lk.new(fv.outputs[0], cl.inputs[0])
    inv = N.new("ShaderNodeMath")
    inv.operation = "SUBTRACT"
    inv.inputs[0].default_value = 1.0
    Lk.new(cl.outputs[0], inv.inputs[1])
    sc = N.new("ShaderNodeVectorMath")
    sc.operation = "SCALE"
    Lk.new(off.outputs["Attribute"], sc.inputs[0])
    Lk.new(inv.outputs[0], sc.inputs["Scale"])
    ng_ = N.new("ShaderNodeVectorMath")
    ng_.operation = "SCALE"
    ng_.inputs["Scale"].default_value = -1.0
    Lk.new(sc.outputs[0], ng_.inputs[0])
    sp = N.new("GeometryNodeSetPosition")
    Lk.new(gi.outputs["Geometry"], sp.inputs["Geometry"])
    Lk.new(ng_.outputs[0], sp.inputs["Offset"])
    rad = N.new("GeometryNodeInputRadius")
    rm = N.new("ShaderNodeMath")
    rm.operation = "MULTIPLY"
    Lk.new(rad.outputs[0], rm.inputs[0])
    Lk.new(cl.outputs[0], rm.inputs[1])
    sr = N.new("GeometryNodeSetCurveRadius")
    Lk.new(sp.outputs["Geometry"], sr.inputs["Curve"])
    Lk.new(rm.outputs[0], sr.inputs["Radius"])
    Lk.new(sr.outputs[0], go.inputs[0])
    return ng


def lower_crescent(P, Pn, w_lips, inner, poly, TC: dict) -> np.ndarray:
    """Per vertex, how far outside the lower lip's wanted outline (5:4:7k) a lower-lip vertex lies on the `neutral`
    key (positions `Pn`): a crescent under the meeting line, `lower_shape[1]` times the visible upper lip's half
    width, its depth `lower_shape[0]` times the lip's own at the middle, falling off as a half ellipse to the
    corners, its edge softened over `lower_shape[2]` m. The lower lip wrapped from a grin is a flat slab, wider and
    deeper than the target's, with square ends; what lies outside takes the chin's stubble paint instead. Also
    returns each lower-lip vertex's depth below the lip's top on `neutral` (0 elsewhere)."""
    hf, wf, soft = TC["lower_shape"]
    upper = P[:, 2] > np.polyval(poly, P[:, 0])
    lowv = (w_lips > 0.5) & ~upper & ~inner
    upv = (w_lips > 0.5) & upper & ~inner
    if not lowv.any() or not upv.any():
        return np.zeros(len(P))
    mx = float(np.median(Pn[w_lips > 0.5, 0]))
    a = wf * float(np.percentile(Pn[upv, 0], 98) - np.percentile(Pn[upv, 0], 2)) / 2
    xb = np.arange(Pn[lowv, 0].min(), Pn[lowv, 0].max() + 0.002, 0.002)
    top = np.full(len(xb), np.nan)
    bot = np.full(len(xb), np.nan)
    for k, x in enumerate(xb):
        m = lowv & (np.abs(Pn[:, 0] - x) < 0.0015)
        if m.sum() > 1:
            top[k], bot[k] = Pn[m, 2].max(), Pn[m, 2].min()
    ok = ~np.isnan(top)
    top_x = np.interp(Pn[:, 0], xb[ok], top[ok])
    mid = ok & (np.abs(xb - mx) < 0.3 * a)
    H0 = float(np.median((top - bot)[mid])) if mid.any() else float(np.nanmedian(top - bot))
    t = (Pn[:, 0] - mx) / max(a, 1e-6)
    D = hf * H0 * np.sqrt(np.clip(1 - t * t, 0, 1))
    out = smoothstep(((top_x - Pn[:, 2]) - D) / float(soft) + 0.5)
    out[np.abs(t) >= 1] = 1.0
    return out * ((w_lips > 0.3) & ~upper & ~inner), (top_x - Pn[:, 2]) * (w_lips > 0.3) * ~upper


def lip_close_paint(P, w_lips, inner, poly, TC: dict, edges=None, low_depth=None):
    """(weight, linear colour) per vertex for a grinning sculpt's closed lips (5:4:7k): the target's lip colour
    (`lip_rgb`, display sRGB), the upper lip (above the meeting line `poly`) times `upper_mul`, and `seam_rgb`
    on the inner lips fading over `seam_w` m onto the visible ones; weight the lips' own (wrap_lips)."""
    lin = lambda c: np.where(np.asarray(c, float) <= 0.04045, np.asarray(c, float) / 12.92, ((np.asarray(c, float) + 0.055) / 1.055) ** 2.4)
    lip, seam = lin(TC["lip_rgb"]), lin(TC.get("seam_rgb", (0.3, 0.15, 0.1)))
    col = np.tile(lip, (len(P), 1))
    upper = P[:, 2] > np.polyval(poly, P[:, 0])
    col[upper] *= float(TC.get("upper_mul", 0.85)) ** 2.2
    if TC.get("lower_rgb"):  # the lower lip's own colour (the target's lip, nearer the upper lip's value)
        col[~upper] = lin(TC["lower_rgb"])
    s = np.zeros(len(P))
    if inner.any():
        kd = KDTree(int(inner.sum()))
        for j, i in enumerate(np.flatnonzero(inner)):
            kd.insert(P[i], j)
        kd.balance()
        d = np.array([kd.find(c)[2] for c in P])
        s = 1 - smoothstep(d / float(TC.get("seam_w", 0.0012)))
        if low_depth is not None and TC.get("seam_low_mm"):  # the seam only at the lips' meeting: the lower lip's
            # inner lip rolled out under it on neutral showed the seam as a dark line under the lower lip
            s = s * (1 - smoothstep((low_depth * 1000 - TC["seam_low_mm"]) / 1.0 + 0.5))
    col = col * (1 - s[:, None]) + seam[None, :] * s[:, None]
    w = np.clip(w_lips, 0, 1)
    if TC.get("soften", 0) and edges is not None:  # the paint's edge blended into the skin round it (a hard edge
        # read as a slab)
        w = laplacian(w[:, None], edges, np.ones(len(w)), int(TC["soften"]))[:, 0]
    if TC.get("under_rgb"):  # the shade under the lower lip (`under_rgb`, `under_amt`, fading over `under_w` m below
        # it): the sculpt's paint there is bare skin, so the lower lip sat on a pale band with nothing under it
        low = (w_lips > 0.5) & ~upper
        if low.any():
            kd2 = KDTree(int(low.sum()))
            for j, i in enumerate(np.flatnonzero(low)):
                kd2.insert(P[i], j)
            kd2.balance()
            d2 = np.array([kd2.find(c)[2] for c in P])
            u = float(TC.get("under_amt", 0.6)) * (1 - smoothstep(d2 / float(TC.get("under_w", 0.006)))) * ~upper * (w_lips < 0.5)
            u = u * (P[:, 1] < np.median(P[low, 1]) + 0.004)  # the skin in front, not the mouth's inside
            col = np.where((w_lips < 0.5)[:, None] & (u > 0)[:, None], lin(TC["under_rgb"])[None, :], col)
            w = np.maximum(w, u)
    if TC.get("taper"):  # the paint fades toward the corners (from taper[0] to taper[1] of the half width), so the
        # lips taper into the corners instead of ending square
        lp = P[w_lips > 0.5]
        mx, hw = float(np.median(lp[:, 0])), float(lp[:, 0].max() - lp[:, 0].min()) / 2
        a_, b_ = TC["taper"]
        w = w * (1 - smoothstep((np.abs(P[:, 0] - mx) / hw - a_) / (b_ - a_)))
    return w, col


def skin_material(color_img, rough_img, normal_img, lid_rgb=None, nos_rgb=None, inlip_rgb=None, patches=(), tail=False, teeth_img=None, lip_paint=None):
    m = bpy.data.materials.new("wrap_skin")
    m.use_nodes = True
    nt = m.node_tree
    bs = nt.nodes["Principled BSDF"]
    t = nt.nodes.new("ShaderNodeTexImage")
    t.image = color_img
    base_col = t.outputs["Color"]
    if teeth_img is not None:  # a grinning sculpt's teeth paint, covered (the same bake with those texels filled in
        # from the lips and skin round them) as the closing keys come on (node wrap_teeth_amount, driven: see build)
        t2 = nt.nodes.new("ShaderNodeTexImage")
        t2.image = teeth_img
        ttm = nt.nodes.new("ShaderNodeMath")
        ttm.name = "wrap_teeth_amount"
        ttm.operation = "MULTIPLY"
        ttm.use_clamp = True
        ttm.inputs[0].default_value = 1.0
        ttm.inputs[1].default_value = 0.0
        mx6 = nt.nodes.new("ShaderNodeMix")
        mx6.data_type = "RGBA"
        ins6 = {sk.identifier: sk for sk in mx6.inputs}
        nt.links.new(ttm.outputs[0], mx6.inputs["Factor"])
        nt.links.new(t.outputs["Color"], ins6["A_Color"])
        nt.links.new(t2.outputs["Color"], ins6["B_Color"])
        base_col = next(o for o in mx6.outputs if o.identifier == "Result_Color")
        if lip_paint is not None:  # the closed lips repainted (see lip_close_paint), by the same driven amount
            lpa = nt.nodes.new("ShaderNodeAttribute")
            lpa.attribute_name = "wrap_lipclose"
            lpf = nt.nodes.new("ShaderNodeMath")
            lpf.name = "wrap_lip_amount"
            lpf.operation = "MULTIPLY"
            lpf.use_clamp = True
            nt.links.new(lpa.outputs["Fac"], lpf.inputs[0])
            nt.links.new(ttm.outputs[0], lpf.inputs[1])
    if lid_rgb is None:
        nt.links.new(base_col, bs.inputs["Base Color"])
    else:  # a closing lid takes the lid skin's colour (see sweep_blink), driven by the `blink` key
        la = nt.nodes.new("ShaderNodeAttribute")
        la.attribute_name = "wrap_lid"
        amt = nt.nodes.new("ShaderNodeMath")
        amt.name = "wrap_lid_amount"  # driven by the head's `blink` key (see build)
        amt.operation = "MULTIPLY"
        amt.inputs[1].default_value = 0.0
        nt.links.new(la.outputs["Fac"], amt.inputs[0])
        lp = nt.nodes.new("ShaderNodeAttribute")
        lp.attribute_name = "wrap_lidpaint"
        mxf = nt.nodes.new("ShaderNodeMath")
        mxf.operation = "MAXIMUM"
        nt.links.new(amt.outputs[0], mxf.inputs[0])
        nt.links.new(lp.outputs["Fac"], mxf.inputs[1])
        mx = nt.nodes.new("ShaderNodeMix")
        mx.data_type = "RGBA"
        nt.links.new(mxf.outputs[0], mx.inputs["Factor"])
        ins = {sk.identifier: sk for sk in mx.inputs}
        nt.links.new(base_col, ins["A_Color"])
        lca = nt.nodes.new("ShaderNodeAttribute")
        lca.attribute_name = "wrap_lid_col"
        nt.links.new(lca.outputs["Color"], ins["B_Color"])
        res = next(o for o in mx.outputs if o.identifier == "Result_Color")
        # the closed lid's lash line: a soft dark line along the upper lid's edge (the sculpt's lashes are paint
        # on the lid skin, which the lid colour covers), mixed in by the same `blink` driver
        lsa = nt.nodes.new("ShaderNodeAttribute")
        lsa.attribute_name = "wrap_lash"
        lam = nt.nodes.new("ShaderNodeMath")
        lam.name = "wrap_lash_amount"
        lam.operation = "MULTIPLY"
        lam.use_clamp = True
        lam.inputs[1].default_value = 0.0
        nt.links.new(lsa.outputs["Fac"], lam.inputs[0])
        mxl = nt.nodes.new("ShaderNodeMix")
        mxl.data_type = "RGBA"
        insl = {sk.identifier: sk for sk in mxl.inputs}
        nt.links.new(lam.outputs[0], mxl.inputs["Factor"])
        nt.links.new(res, insl["A_Color"])
        insl["B_Color"].default_value = (0.022, 0.011, 0.008, 1.0)
        res = next(o for o in mxl.outputs if o.identifier == "Result_Color")
        if inlip_rgb is not None:  # inner lips: the visible lips' colour (see build: their bake is whatever sat there)
            ia = nt.nodes.new("ShaderNodeAttribute")
            ia.attribute_name = "wrap_inlip"
            mx3 = nt.nodes.new("ShaderNodeMix")
            mx3.data_type = "RGBA"
            ins3 = {sk.identifier: sk for sk in mx3.inputs}
            nt.links.new(ia.outputs["Fac"], mx3.inputs["Factor"])
            nt.links.new(res, ins3["A_Color"])
            ic = nt.nodes.new("ShaderNodeAttribute")
            ic.attribute_name = "wrap_inlip_col"
            nt.links.new(ic.outputs["Color"], ins3["B_Color"])
            res = next(o for o in mx3.outputs if o.identifier == "Result_Color")
        if tail:  # the smile's painted tails and cheek creases beside the mouth corners, covered by the skin round
            # them (wrap_tail_col) as `viseme_O` puckers the mouth (driven: node wrap_tail_amount, see build)
            ta = nt.nodes.new("ShaderNodeAttribute")
            ta.attribute_name = "wrap_tail"
            tam = nt.nodes.new("ShaderNodeMath")
            tam.name = "wrap_tail_amount"
            tam.operation = "MULTIPLY"
            tam.use_clamp = True
            tam.inputs[1].default_value = 0.0
            nt.links.new(ta.outputs["Fac"], tam.inputs[0])
            mx5 = nt.nodes.new("ShaderNodeMix")
            mx5.data_type = "RGBA"
            ins5 = {sk.identifier: sk for sk in mx5.inputs}
            nt.links.new(tam.outputs[0], mx5.inputs["Factor"])
            nt.links.new(res, ins5["A_Color"])
            tc = nt.nodes.new("ShaderNodeAttribute")
            tc.attribute_name = "wrap_tail_col"
            nt.links.new(tc.outputs["Color"], ins5["B_Color"])
            res = next(o for o in mx5.outputs if o.identifier == "Result_Color")
        for an_, rgb_ in patches:  # static patches: a point attribute mixes in a flat colour (or, named, a colour
            # attribute's)
            pa = nt.nodes.new("ShaderNodeAttribute")
            pa.attribute_name = an_
            mx4 = nt.nodes.new("ShaderNodeMix")
            mx4.data_type = "RGBA"
            ins4 = {sk.identifier: sk for sk in mx4.inputs}
            nt.links.new(pa.outputs["Fac"], mx4.inputs["Factor"])
            nt.links.new(res, ins4["A_Color"])
            if isinstance(rgb_, str):
                pc_ = nt.nodes.new("ShaderNodeAttribute")
                pc_.attribute_name = rgb_
                nt.links.new(pc_.outputs["Color"], ins4["B_Color"])
            else:
                ins4["B_Color"].default_value = (*[float(v) for v in rgb_], 1.0)
            res = next(o for o in mx4.outputs if o.identifier == "Result_Color")
        if nos_rgb is not None:  # nostrils: a soft darkened nose colour over the membranes (see nostril_cover)
            na = nt.nodes.new("ShaderNodeAttribute")
            na.attribute_name = "wrap_nos"
            mx2 = nt.nodes.new("ShaderNodeMix")
            mx2.data_type = "RGBA"
            ins2 = {sk.identifier: sk for sk in mx2.inputs}
            nt.links.new(na.outputs["Fac"], mx2.inputs["Factor"])
            nt.links.new(res, ins2["A_Color"])
            ins2["B_Color"].default_value = (*[float(v) for v in nos_rgb], 1.0)
            res = next(o for o in mx2.outputs if o.identifier == "Result_Color")
        nt.links.new(res, bs.inputs["Base Color"])
    tr = nt.nodes.new("ShaderNodeTexImage")
    tr.image = rough_img
    rough_img.colorspace_settings.name = "Non-Color"
    if lid_rgb is None:
        nt.links.new(tr.outputs["Color"], bs.inputs["Roughness"])
    else:  # the lid skin is skin-rough: the sculpt's glossy eye, baked onto the corners, glints on a closed lid
        mr = nt.nodes.new("ShaderNodeMix")
        mr.data_type = "FLOAT"
        nt.links.new(mxf.outputs[0], mr.inputs["Factor"])
        insr = {sk.identifier: sk for sk in mr.inputs}
        nt.links.new(tr.outputs["Color"], insr["A_Float"])
        insr["B_Float"].default_value = 0.55
        nt.links.new(next(o for o in mr.outputs if o.identifier == "Result_Float"), bs.inputs["Roughness"])
    tn = nt.nodes.new("ShaderNodeTexImage")
    tn.image = normal_img
    normal_img.colorspace_settings.name = "Non-Color"
    nm = nt.nodes.new("ShaderNodeNormalMap")
    nt.links.new(tn.outputs["Color"], nm.inputs["Color"])
    # the baked sculpt normals only where the surface was wrapped onto it (not on lips and lids, which differ)
    at = nt.nodes.new("ShaderNodeAttribute")
    at.attribute_name = "wrap_w"
    nm_ = nt.nodes.new("ShaderNodeMath")
    nm_.operation = "MULTIPLY"
    nm_.inputs[1].default_value = 1.0
    nt.links.new(at.outputs["Fac"], nm_.inputs[0])
    nt.links.new(nm_.outputs[0], nm.inputs["Strength"])
    nt.links.new(nm.outputs["Normal"], bs.inputs["Normal"])
    if lid_rgb is not None:  # nor on the lid a blink stretches (the sculpt's lid relief would streak over it)
        one_m = nt.nodes.new("ShaderNodeMath")
        one_m.operation = "SUBTRACT"
        one_m.inputs[0].default_value = 1.0
        one_m.use_clamp = True
        nt.links.new(amt.outputs[0], one_m.inputs[1])
        nt.links.new(one_m.outputs[0], nm_.inputs[1])
        if tail:  # nor on the covered tails (their creases are in the normals too)
            one_t = nt.nodes.new("ShaderNodeMath")
            one_t.operation = "SUBTRACT"
            one_t.inputs[0].default_value = 1.0
            one_t.use_clamp = True
            nt.links.new(tam.outputs[0], one_t.inputs[1])
            nm2 = nt.nodes.new("ShaderNodeMath")
            nm2.operation = "MULTIPLY"
            nt.links.new(nm_.outputs[0], nm2.inputs[0])
            nt.links.new(one_t.outputs[0], nm2.inputs[1])
            nt.links.new(nm2.outputs[0], nm.inputs["Strength"])
    bs.inputs["Subsurface Weight"].default_value = 0.22
    bs.inputs["Subsurface Radius"].default_value = (1.0, 0.45, 0.25)
    bs.inputs["Subsurface Scale"].default_value = 0.012
    bs.inputs["Specular IOR Level"].default_value = 0.4
    if lid_rgb is not None:  # ... dull and without subsurface scattering: a closed lid's outer corner folds through
        # the lower lid, and the scattering walk in that fold glowed white
        fsub = mxf.outputs[0]
        if tail:  # and none under the covered tails of a pucker: drawn in close over the mouth's inside, the
            # scattering walk reached its dark faces and greyed the cheek beside the lips
            fmx = nt.nodes.new("ShaderNodeMath")
            fmx.operation = "MAXIMUM"
            nt.links.new(mxf.outputs[0], fmx.inputs[0])
            nt.links.new(tam.outputs[0], fmx.inputs[1])
            fsub = fmx.outputs[0]
        for inp, a_, b_ in (("Specular IOR Level", 0.4, 0.08), ("Subsurface Weight", 0.22, 0.0)):
            ms = nt.nodes.new("ShaderNodeMix")
            ms.data_type = "FLOAT"
            nt.links.new(fsub if inp == "Subsurface Weight" else mxf.outputs[0], ms.inputs["Factor"])
            inss = {sk.identifier: sk for sk in ms.inputs}
            inss["A_Float"].default_value = a_
            inss["B_Float"].default_value = b_
            nt.links.new(next(o for o in ms.outputs if o.identifier == "Result_Float"), bs.inputs[inp])
    if lip_paint is not None:  # the repainted lips go over every other colour (the inner lips' colour is the
        # nearest visible lip's bake, here the teeth paint, which showed as pale wedges where a viseme rolls them out)
        lk = bs.inputs["Base Color"].links[0]
        lpc_ = nt.nodes.new("ShaderNodeAttribute")
        lpc_.attribute_name = "wrap_lipclose_col"
        mx7 = nt.nodes.new("ShaderNodeMix")
        mx7.data_type = "RGBA"
        ins7 = {sk.identifier: sk for sk in mx7.inputs}
        nt.links.new(nt.nodes["wrap_lip_amount"].outputs[0], mx7.inputs["Factor"])
        nt.links.new(lk.from_socket, ins7["A_Color"])
        nt.links.new(lpc_.outputs["Color"], ins7["B_Color"])
        nt.links.new(next(o for o in mx7.outputs if o.identifier == "Result_Color"), bs.inputs["Base Color"])
        # and at least lip_paint rough (the bake's teeth paint is glossy)
        lk = bs.inputs["Roughness"].links[0]
        rmx = nt.nodes.new("ShaderNodeMath")
        rmx.operation = "MAXIMUM"
        rmx.inputs[1].default_value = lip_paint
        rmm = nt.nodes.new("ShaderNodeMix")
        rmm.data_type = "FLOAT"
        insm = {sk.identifier: sk for sk in rmm.inputs}
        nt.links.new(lk.from_socket, insm["A_Float"])
        nt.links.new(lk.from_socket, rmx.inputs[0])
        nt.links.new(rmx.outputs[0], insm["B_Float"])
        nt.links.new(nt.nodes["wrap_lip_amount"].outputs[0], rmm.inputs["Factor"])
        nt.links.new(next(o for o in rmm.outputs if o.identifier == "Result_Float"), bs.inputs["Roughness"])
    backface_mix(m, dark=True)
    return m


def backface_mix(m, dark: bool):
    """Seen from behind, a surface is mouth-dark (`dark`: the skin's inside, seen through an open mouth) or not seen
    at all (the mouth bag, wherever an expression carries it out through the chin or the mouth corners)."""
    nt = m.node_tree
    out = next(n for n in nt.nodes if n.type == "OUTPUT_MATERIAL")
    src = out.inputs["Surface"].links[0].from_socket
    geo = nt.nodes.new("ShaderNodeNewGeometry")
    fac = geo.outputs["Backfacing"]
    if dark:  # ... except the lips: where a viseme rolls the inner lip through the outer one it shows as lip
        lw = nt.nodes.new("ShaderNodeAttribute")
        lw.attribute_name = "wrap_lipw"
        inv = nt.nodes.new("ShaderNodeMath")
        inv.operation = "SUBTRACT"
        inv.inputs[0].default_value = 1.0
        inv.use_clamp = True
        nt.links.new(lw.outputs["Fac"], inv.inputs[1])
        mul = nt.nodes.new("ShaderNodeMath")
        mul.operation = "MULTIPLY"
        nt.links.new(geo.outputs["Backfacing"], mul.inputs[0])
        nt.links.new(inv.outputs[0], mul.inputs[1])
        mz = nt.nodes.new("ShaderNodeAttribute")  # ... and only around the mouth: elsewhere (a lid margin a blink
        mz.attribute_name = "wrap_mouth"  # turns edge-on, a fold on the neck) the inside shows as the skin
        mul2 = nt.nodes.new("ShaderNodeMath")
        mul2.operation = "MULTIPLY"
        nt.links.new(mul.outputs[0], mul2.inputs[0])
        nt.links.new(mz.outputs["Fac"], mul2.inputs[1])
        fac = mul2.outputs[0]
    if dark:
        other = nt.nodes.new("ShaderNodeBsdfDiffuse")
        other.inputs["Color"].default_value = (0.03, 0.006, 0.007, 1)
    else:
        other = nt.nodes.new("ShaderNodeBsdfTransparent")
    mix = nt.nodes.new("ShaderNodeMixShader")
    nt.links.new(fac, mix.inputs["Fac"])
    nt.links.new(src, mix.inputs[1])
    nt.links.new(other.outputs[0], mix.inputs[2])
    nt.links.new(mix.outputs[0], out.inputs["Surface"])


def flat_material(name, rgb, rough, sss=0.0):
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    bs = m.node_tree.nodes["Principled BSDF"]
    bs.inputs["Base Color"].default_value = (*rgb, 1.0)
    bs.inputs["Roughness"].default_value = rough
    bs.inputs["Subsurface Weight"].default_value = sss
    bs.inputs["Subsurface Radius"].default_value = (1.0, 0.2, 0.1)
    bs.inputs["Subsurface Scale"].default_value = 0.004
    return m


def blob(name, scale, at, mat, parent):
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=32, v_segments=16, radius=1.0)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    for pl in me.polygons:
        pl.use_smooth = True
    me.materials.append(mat)
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    o.location, o.scale = at, scale
    bpy.context.view_layer.update()
    mw = o.matrix_world.copy()
    o.parent = parent
    o.matrix_world = mw
    return o


def tooth_row(name, half_w, height, depth, arch, at, mat, lower=False):
    """A row of teeth: ten rounded teeth (incisors, canines, premolars each side, widest at the middle) along a
    slight arch (`arch` further back at the row's ends), small gaps between them so the separate teeth read, edges
    level along the bite (upper teeth hang from the top, lower stand up from the bottom). One object at `at`."""
    rel = np.array([1.0, 0.75, 0.72, 0.62, 0.58]) if not lower else np.array([0.62, 0.66, 0.78, 0.75, 0.72])
    hts = np.array([1.0, 0.9, 0.95, 0.8, 0.75])
    xs_e = np.concatenate([[0], np.cumsum(rel)]) / rel.sum() * half_w
    bm = bmesh.new()
    for sd in (1.0, -1.0):
        for i in range(5):
            xc = sd * (xs_e[i] + xs_e[i + 1]) / 2
            w_ = (xs_e[i + 1] - xs_e[i]) * 0.99
            h_ = height * hts[i]
            yb = arch * (xc / half_w) ** 2
            ang = math.atan(2 * arch * xc / half_w ** 2)
            g = bmesh.ops.create_uvsphere(bm, u_segments=12, v_segments=8, radius=1.0)
            vs = g["verts"]
            zc = (-h_ / 2) if not lower else (h_ / 2)
            for v in vs:
                x, y, z = v.co
                # a rounded box: squarer than a sphere (the biting edge flat, the face nearly flat)
                x, y, z = (np.sign(c) * abs(c) ** 0.3 for c in (x, y, z))
                x, y, z = x * w_ / 2, y * depth / 2, z * h_ / 2
                ca, sa = math.cos(ang), math.sin(ang)
                v.co = (xc + ca * x - sa * y, yb + sa * x + ca * y, zc + z)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    for pl in me.polygons:
        pl.use_smooth = True
    me.materials.append(mat)
    o = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(o)
    o.location = at
    bpy.context.view_layer.update()
    return o


def drop_bag(head, w_lips, w_int, rings: int) -> int:
    """Remove MPFB's mouth bag beyond `rings` face rings from the lips (shape keys, groups and attributes kept).
    Warped onto a wide smiling mouth it folds out through the chin and the mouth corners on the open visemes; the
    fresh cavity behind the lips and the skin's dark back faces show as the mouth's inside instead."""
    me = head.data
    bm = bmesh.new()
    bm.from_mesh(me)
    bm.verts.ensure_lookup_table()
    near = set(np.flatnonzero(w_lips > 0.5).tolist())
    for _ in range(rings):
        grow = set()
        for i in near:
            for f in bm.verts[i].link_faces:
                grow.update(v.index for v in f.verts)
        near |= grow
    dead = [f for f in bm.faces if all(w_int[v.index] > 0.5 for v in f.verts) and not all(v.index in near for v in f.verts)]
    lipset = set(np.flatnonzero(w_lips > 0.5).tolist())
    for f in bm.faces:  # inner-lip faces left in the bag's material are lip (they roll out on M and at the corners)
        if f.material_index == 1 and all(v.index in lipset for v in f.verts):
            f.material_index = 0
    bmesh.ops.delete(bm, geom=dead, context="FACES")
    bm.to_mesh(me)
    bm.free()
    me.update()
    return len(dead)


def follow_face(cv, head, me, P, eyes=None, lid_edge=None):
    """Make a hair-curves object follow the wrapped face's shape keys: each strand's root gets the UV of the nearest
    skin point; a geometry-nodes modifier samples the evaluated head there (position minus its `wrap_rest`) and
    moves the whole strand by that offset. The curves are put into the head's space (the head sits at identity)."""
    mw = np.array(cv.matrix_world)
    pts = curve_points(cv)
    cv.parent = head
    cv.matrix_parent_inverse.identity()
    cv.matrix_basis.identity()
    off = np.empty(len(cv.data.curves) + 1, int)
    cv.data.curve_offset_data.foreach_get("value", off)
    roots = off[:-1]
    me.calc_loop_triangles()
    lt = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("vertices", lt)
    lt = lt.reshape(-1, 3)
    ll = np.empty(len(me.loop_triangles) * 3, int)
    me.loop_triangles.foreach_get("loops", ll)
    ll = ll.reshape(-1, 3)
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers["UVMap"].data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    bvh = bvh_of(P, lt)
    puv = np.zeros((len(pts), 3), np.float32)
    n_per = np.diff(off)
    lashes = eyes and cv.name.startswith("lashes") and lid_edge is not None
    if lashes:  # lash roots go onto the lid's very edge (the most `lid_edge` vertex nearby: front of the lid at the
        # opening's rim), not the margin strip behind it or the lid skin above, which poke through a closed lid
        kdv = KDTree(len(P))
        for i, c in enumerate(P):
            kdv.insert(c, i)
        kdv.balance()
        vuv = np.zeros((len(P), 2))
        vli = np.empty(len(me.loops), int)
        me.loops.foreach_get("vertex_index", vli)
        vuv[vli] = uv
        vnr = np.empty(len(P) * 3)
        me.vertex_normals.foreach_get("vector", vnr)
        vnr = vnr.reshape(-1, 3)
    for ci, (r0, n) in enumerate(zip(roots, n_per)):
        if lashes:
            near = kdv.find_range(Vector(pts[r0]), 0.003) or [kdv.find(Vector(pts[r0]))]
            vi_ = max((it[1] for it in near), key=lambda i: lid_edge[i])
            pts[r0 : r0 + n] += P[vi_] + 0.0002 * vnr[vi_] - pts[r0]
            puv[r0 : r0 + n, :2] = vuv[vi_]
            continue
        loc, nrm, ti, _ = bvh.find_nearest(Vector(pts[r0]))
        if cv.name.startswith("brows"):  # brows: the root goes straight back onto the skin, seen from the front
            # (to the nearest point, roots off a brow ridge the wrap shaped a little differently slid sideways
            # together: clumps and bare gaps)
            hit = bvh.ray_cast(Vector(pts[r0] + np.array([0.0, -0.01, 0.0])), Vector((0.0, 1.0, 0.0)), 0.03)
            if hit[0] is not None:
                loc, nrm, ti = hit[0], hit[1], hit[2]
        # the strand is moved so its root sits on the wrapped skin (the sculpt's finer relief, which the
        # strands were rooted on, is smoothed away by the wrap: floating strands cast dark spots)
        pts[r0 : r0 + n] += np.array(loc) + 0.0002 * np.array(nrm) - pts[r0]
        a_, b_, c_ = P[lt[ti]]
        v0, v1, v2 = b_ - a_, c_ - a_, np.array(loc) - a_
        d00, d01, d11, d20, d21 = v0 @ v0, v0 @ v1, v1 @ v1, v2 @ v0, v2 @ v1
        den = d00 * d11 - d01 * d01 or 1e-12
        wv = (d11 * d20 - d01 * d21) / den
        ww = (d00 * d21 - d01 * d20) / den
        u = (1 - wv - ww) * uv[ll[ti, 0]] + wv * uv[ll[ti, 1]] + ww * uv[ll[ti, 2]]
        puv[r0 : r0 + n, :2] = u
    if cv.name.startswith("brows"):  # strands lying along the sculpt's skin dip under the wrapped skin where it is
        # a touch fuller (only the tops showed: thin scratchy lines): every point is kept just outside it
        lifted = 0
        for i in range(len(pts)):
            loc, nrm, _, _ = bvh.find_nearest(Vector(pts[i]))
            if loc is None:
                continue
            d = float(np.dot(pts[i] - np.array(loc), np.array(nrm)))
            if d < 0.00035:  # (clear of the render's subdivided skin too)
                pts[i] += (0.00035 - d) * np.array(nrm)
                lifted += 1
        print(f"wrap: {cv.name}: {lifted} of {len(pts)} points lifted out of the skin")
    cv.data.attributes["position"].data.foreach_set("vector", pts.astype(np.float32).ravel())
    at = cv.data.attributes.get("wrap_uv") or cv.data.attributes.new("wrap_uv", "FLOAT_VECTOR", "POINT")
    at.data.foreach_set("vector", puv.ravel())
    # lashes turn with their lid about the eye's horizontal axis (translated, they would stand up through a
    # closed lid); brows only translate
    piv = np.zeros((len(pts), 3), np.float32)
    spin = np.zeros(len(pts), np.float32)
    if eyes and cv.name.startswith("lashes"):
        for r0, n in zip(roots, n_per):
            e = min(eyes.values(), key=lambda e: np.linalg.norm(pts[r0] - e["c"]))
            if np.linalg.norm(pts[r0] - e["c"]) < 1.8 * e["r"]:
                piv[r0 : r0 + n] = e["c"]
                spin[r0 : r0 + n] = 1.0
    for nm_, dt_, arr in (("wrap_pivot", "FLOAT_VECTOR", piv), ("wrap_spin", "FLOAT", spin)):
        a_ = cv.data.attributes.get(nm_) or cv.data.attributes.new(nm_, dt_, "POINT")
        a_.data.foreach_set("vector" if dt_ == "FLOAT_VECTOR" else "value", arr.ravel())
    ng = bpy.data.node_groups.get("wrap_follow_face") or _follow_group(head)
    md = cv.modifiers.new("wrap_follow", "NODES")
    md.node_group = ng


def _follow_group(head):
    ng = bpy.data.node_groups.new("wrap_follow_face", "GeometryNodeTree")
    ng.interface.new_socket("Geometry", in_out="INPUT", socket_type="NodeSocketGeometry")
    ng.interface.new_socket("Geometry", in_out="OUTPUT", socket_type="NodeSocketGeometry")
    N, Lk = ng.nodes, ng.links
    gi, go = N.new("NodeGroupInput"), N.new("NodeGroupOutput")
    oi = N.new("GeometryNodeObjectInfo")
    oi.transform_space = "RELATIVE"
    oi.inputs["Object"].default_value = head
    uvmap = N.new("GeometryNodeInputNamedAttribute")
    uvmap.data_type = "FLOAT_VECTOR"
    uvmap.inputs["Name"].default_value = "UVMap"
    rest = N.new("GeometryNodeInputNamedAttribute")
    rest.data_type = "FLOAT_VECTOR"
    rest.inputs["Name"].default_value = "wrap_rest"
    wuv = N.new("GeometryNodeInputNamedAttribute")
    wuv.data_type = "FLOAT_VECTOR"
    wuv.inputs["Name"].default_value = "wrap_uv"
    pos = N.new("GeometryNodeInputPosition")
    outs = []
    for val in (pos.outputs[0], rest.outputs["Attribute"]):
        su = N.new("GeometryNodeSampleUVSurface")
        su.data_type = "FLOAT_VECTOR"
        Lk.new(oi.outputs["Geometry"], su.inputs["Mesh"])
        Lk.new(val, su.inputs["Value"])
        Lk.new(uvmap.outputs["Attribute"], su.inputs["Source UV Map"])
        Lk.new(wuv.outputs["Attribute"], su.inputs["Sample UV"])
        outs.append(su.outputs["Value"])
    piv = N.new("GeometryNodeInputNamedAttribute")
    piv.data_type = "FLOAT_VECTOR"
    piv.inputs["Name"].default_value = "wrap_pivot"
    spin = N.new("GeometryNodeInputNamedAttribute")
    spin.data_type = "FLOAT"
    spin.inputs["Name"].default_value = "wrap_spin"

    def elev(v):
        """Angle of a point about the eye's x axis (atan2(z, -y) of its offset from the pivot)."""
        d = N.new("ShaderNodeVectorMath")
        d.operation = "SUBTRACT"
        Lk.new(v, d.inputs[0])
        Lk.new(piv.outputs["Attribute"], d.inputs[1])
        sx = N.new("ShaderNodeSeparateXYZ")
        Lk.new(d.outputs[0], sx.inputs[0])
        ny = N.new("ShaderNodeMath")
        ny.operation = "MULTIPLY"
        ny.inputs[1].default_value = -1.0
        Lk.new(sx.outputs["Y"], ny.inputs[0])
        at2 = N.new("ShaderNodeMath")
        at2.operation = "ARCTAN2"
        Lk.new(sx.outputs["Z"], at2.inputs[0])
        Lk.new(ny.outputs[0], at2.inputs[1])
        return at2.outputs[0]

    dang = N.new("ShaderNodeMath")
    dang.operation = "SUBTRACT"
    Lk.new(elev(outs[0]), dang.inputs[0])
    Lk.new(elev(outs[1]), dang.inputs[1])
    ang = N.new("ShaderNodeMath")
    ang.operation = "MULTIPLY"
    Lk.new(dang.outputs[0], ang.inputs[0])
    Lk.new(spin.outputs["Attribute"], ang.inputs[1])
    # the turn about x is clockwise in (-y, z) for a growing angle: rotate by -angle
    nang = N.new("ShaderNodeMath")
    nang.operation = "MULTIPLY"
    nang.inputs[1].default_value = -1.0
    Lk.new(ang.outputs[0], nang.inputs[0])

    def rot(v):
        r = N.new("ShaderNodeVectorRotate")
        r.rotation_type = "X_AXIS"
        Lk.new(v, r.inputs["Vector"])
        Lk.new(piv.outputs["Attribute"], r.inputs["Center"])
        Lk.new(nang.outputs[0], r.inputs["Angle"])
        return r.outputs[0]

    # new position: the point turned with its lid, plus what the turn leaves of the root's motion
    res = N.new("ShaderNodeVectorMath")
    res.operation = "SUBTRACT"
    Lk.new(outs[0], res.inputs[0])
    Lk.new(rot(outs[1]), res.inputs[1])
    add = N.new("ShaderNodeVectorMath")
    add.operation = "ADD"
    Lk.new(rot(pos.outputs[0]), add.inputs[0])
    Lk.new(res.outputs[0], add.inputs[1])
    # ... and lashes draw in to their root as the lid closes (the closed lid's lash line is drawn on the skin;
    # the short lash cards would stand as stubble on it)
    ab = N.new("ShaderNodeMath")
    ab.operation = "ABSOLUTE"
    Lk.new(ang.outputs[0], ab.inputs[0])
    fr = N.new("ShaderNodeMath")
    fr.operation = "DIVIDE"
    fr.use_clamp = True
    fr.inputs[1].default_value = 0.35
    Lk.new(ab.outputs[0], fr.inputs[0])
    keep = N.new("ShaderNodeMath")
    keep.operation = "SUBTRACT"
    keep.inputs[0].default_value = 1.0
    Lk.new(fr.outputs[0], keep.inputs[1])
    off_ = N.new("ShaderNodeVectorMath")
    off_.operation = "SUBTRACT"
    Lk.new(add.outputs[0], off_.inputs[0])
    Lk.new(outs[0], off_.inputs[1])
    sc_ = N.new("ShaderNodeVectorMath")
    sc_.operation = "SCALE"
    Lk.new(off_.outputs[0], sc_.inputs[0])
    Lk.new(keep.outputs[0], sc_.inputs["Scale"])
    fin = N.new("ShaderNodeVectorMath")
    fin.operation = "ADD"
    Lk.new(outs[0], fin.inputs[0])
    Lk.new(sc_.outputs[0], fin.inputs[1])
    sp = N.new("GeometryNodeSetPosition")
    Lk.new(gi.outputs["Geometry"], sp.inputs["Geometry"])
    Lk.new(fin.outputs[0], sp.inputs["Position"])
    # ... and thin out with it (drawn in at full width they bunched into a bright blob at the outer corner)
    rad = N.new("GeometryNodeInputRadius")
    rm = N.new("ShaderNodeMath")
    rm.operation = "MULTIPLY"
    Lk.new(rad.outputs[0], rm.inputs[0])
    Lk.new(keep.outputs[0], rm.inputs[1])
    sr = N.new("GeometryNodeSetCurveRadius")
    Lk.new(sp.outputs["Geometry"], sr.inputs["Curve"])
    Lk.new(rm.outputs[0], sr.inputs["Radius"])
    Lk.new(sr.outputs[0], go.inputs[0])
    return ng


# --------------------------------------------------------------------------- debug image


def debug_front(path, co_b, rgb_b, lm_b, co_w, lm_w):
    from PIL import Image, ImageDraw

    lo = co_b.min(0)
    hi = co_b.max(0)
    S = 900 / max(hi[0] - lo[0], hi[2] - lo[2])
    W, H = int((hi[0] - lo[0]) * S) + 40, int((hi[2] - lo[2]) * S) + 40

    def px(p):
        return (20 + (p[0] - lo[0]) * S, 20 + (hi[2] - p[2]) * S)

    zbuf = np.full((H, W), np.inf)
    img = np.zeros((H, W, 3), np.uint8) + 40
    order = np.argsort(-co_b[:, 1])
    xs = (20 + (co_b[:, 0] - lo[0]) * S).astype(int)
    ys = (20 + (hi[2] - co_b[:, 2]) * S).astype(int)
    col = (np.clip(rgb_b, 0, 1) * 255).astype(np.uint8)
    for i in order:
        x, y = xs[i], ys[i]
        if 0 <= x < W and 0 <= y < H:
            img[max(0, y - 1) : y + 2, max(0, x - 1) : x + 2] = col[i]
    im = Image.fromarray(img)
    d = ImageDraw.Draw(im)
    if co_w is not None:
        for p in co_w[:: 3]:
            if p[1] < np.median(co_w[:, 1]):
                x, y = px(p)
                d.point((x, y), fill=(80, 200, 255))
    for k, p in lm_b.items():
        x, y = px(p)
        d.ellipse((x - 4, y - 4, x + 4, y + 4), outline=(255, 40, 40), width=2)
    for k, p in (lm_w or {}).items():
        x, y = px(p)
        d.line((x - 4, y, x + 4, y), fill=(40, 255, 40), width=2)
        d.line((x, y - 4, x, y + 4), fill=(40, 255, 40), width=2)
    im.save(path)


# --------------------------------------------------------------------------- build


def build(params: dict) -> dict:
    p = dict(params)
    if "rest_seal" not in p:
        raise SystemExit("wrap: params lack the wrap settings; build through `python -m dma_studio.sprint.wrap` (5:4:7k)")
    out = Path(p["out"])
    if out.exists():
        raise SystemExit(f"wrap: {out} exists; candidates are never overwritten (pick a new name)")
    dbg_dir = Path(p["debug_dir"])
    dbg_dir.mkdir(parents=True, exist_ok=True)
    dbg: dict = {}
    AK = p.get("arkit")  # the standard ARKit rig (5:4:15g) in place of the 5:4:7k key set
    M = mpfb_head(dbg, arkit=bool(AK))

    # ---- the sculpt and its assembly, appended into the same file
    src = Path(p["src"])
    with bpy.data.libraries.load(str(src), link=False) as (df, dt):
        dt.objects = list(df.objects)
    for o in dt.objects:
        bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    objs = [o for o in dt.objects if o is not None]
    hd = next(o for o in objs if o.type == "MESH" and o.name.startswith(p.get("head_name", "head")) and len(o.data.vertices) > 20000)
    eyes_b = sculpt_eyes(objs)
    co_b = world_co(hd)
    tri_b = tris_of(hd.data)
    # outer surface of the sculpt: not inside the kit eyeballs (the carved openings)
    inside_eye = np.zeros(len(co_b), bool)
    for e in eyes_b.values():
        inside_eye |= np.linalg.norm(co_b - e["c"], axis=1) < 1.0 * e["r"]
    outer_b = ~inside_eye
    brow_ob = next((o for o in objs if o.type == "CURVES" and o.name.startswith("brows")), None)
    lm_b, mouth_b, lipmask_b = sculpt_landmarks(hd, co_b, outer_b, eyes_b, dbg, curve_points(brow_ob) if brow_ob else None, bvh_of(co_b, tri_b), p["lip_tail"], p.get("lip_find"))
    rgb_b = vertex_rgb(hd)

    lm_m = M["lm"]
    if p.get("chin_bottom"):  # 5:4:15u: the chin's underside as a landmark too (MPFB's chin bottom sat 5 mm above
        # the sculpt's with only the chin's front matched: the wrapped face read 3% shorter)
        lm_m = dict(lm_m)
        lm_m["chin_bottom"] = chin_bottom(M["rest"], M["outer"], lm_m)
        lm_b["chin_bottom"] = chin_bottom(co_b, outer_b, lm_b)
        dbg["chin_bottom"] = [np.round(lm_m["chin_bottom"], 4).tolist(), np.round(lm_b["chin_bottom"], 4).tolist()]
    names = [k for k in lm_m if k in lm_b]
    A = np.array([lm_m[k] for k in names])
    B = np.array([lm_b[k] for k in names])
    s, R, t = similarity(A, B)
    sim = (A @ R.T) * s + t
    dbg["similarity"] = {"scale": float(s), "rms_mm": float(np.sqrt(((sim - B) ** 2).sum(1).mean()) * 1000),
                         "per_landmark_mm": {k: round(float(np.linalg.norm(a - b) * 1000), 1) for k, a, b in zip(names, sim, B)}}
    # ---- the MPFB head cut: its neck as long, relative to the chin, as the sculpt's
    sz = (lm_b["crown"][2] - lm_b["chin"][2]) / (lm_m["crown"][2] - lm_m["chin"][2])
    cut_z = lm_m["chin"][2] - (lm_b["chin"][2] - co_b[:, 2].min()) / sz * p["neck_keep"]
    ob, used = head_mesh(M, cut_z)
    # ---- warp and wrap, twice: the second pass moves the lid landmarks by the error the first measured on the
    # render surface (MPFB's rounded lid margins, smoothed by subdivision, open wider than the lash line)
    lm_t = dict(lm_b)

    def rest_surface(X):
        """The rest shape as saved: skin off the eyeballs, the lips sealed by `rest_seal` of mouth-compression."""
        seal_ = subco.get("expr_mouth-compression")
        if seal_ is not None and p["rest_seal"]:
            X = X + p["rest_seal"] * (seal_ - P0)
        return clear_eyes(X, eyes_b)

    for lid_pass in range(p["lid_iters"] + 1):
        B = np.array([lm_t[k] for k in names])
        tps = TPS(A, B, p["tps_reg"])
        rest = M["rest"][used]
        sets = {"rest": tps(rest)}
        # face-unit motion goes through the warp's local Jacobian with its stretch clamped: carried through the
        # warp itself, the strong stretch between MPFB's small mouth and the sculpt's wide smile multiplied the
        # jaw and lip motion (a quarter-open jaw dropped the lower lip 3 cm and folded it through the chin)
        J = clamped_jacobian(tps, rest, s * p["delta_gain"][0], s * p["delta_gain"][1])
        gains = []
        for k, d in M["deltas"].items():
            if np.abs(d[used]).max() > 1e-6:
                du = d[used]
                sets[k] = sets["rest"] + np.einsum("nij,nj->ni", J, du)
                big = np.linalg.norm(du, axis=1) > 0.001
                if big.any():
                    gains.append(float(np.median(np.linalg.norm(tps(rest[big] + du[big]) - sets["rest"][big], axis=1) / np.linalg.norm(du[big], axis=1))))
        dbg["tps_delta_gain_median_max"] = [float(np.median(gains)), float(np.max(gains))] if gains else None
        dbg["keys"] = len(sets) - 1
        base_tps = sets["rest"]
        # foldover check of the warp
        me0 = ob.data
        t0 = tris_of(me0)
        n_before = np.cross(rest[t0[:, 1]] - rest[t0[:, 0]], rest[t0[:, 2]] - rest[t0[:, 0]])
        n_after = np.cross(base_tps[t0[:, 1]] - base_tps[t0[:, 0]], base_tps[t0[:, 2]] - base_tps[t0[:, 0]])
        dbg["tps_flipped_tris"] = int(((n_before * n_after).sum(1) < 0).sum())
        sub, subco = subdivide_sets(ob, sets)
        w_lips = group_weights(ob, sub, "wrap_lips")
        w_int = group_weights(ob, sub, "wrap_interior")
        w_nos = group_weights(ob, sub, "wrap_nostril")
        P0 = subco["rest"]
        edges = edges_of(sub)
        # nostrils closed by a membrane (positions filled harmonically from the nose around them), then wrapped with
        # the rest of the nose: kept open they read as dark holes, wrapped flat they crumple
        nos = w_nos > 0.5
        if nos.any():
            P_new = harmonic_fill(P0 * (~nos)[:, None], ~nos, edges)
            for k in list(subco):
                if k != "rest":
                    dv = subco[k] - P0
                    subco[k] = P_new + harmonic_fill(dv * (~nos)[:, None], ~nos, edges)
            P0 = subco["rest"] = P_new
        dbg["nostril_membrane_verts"] = int(nos.sum())

        # ---- wrap weight: zero on lips / mouth interior / lids, one on the rest of the head
        # the ramp is measured from the lips and the mouth bag's lip-side rim only: the deep bag must not hold the jaw
        # and chin skin off the sculpt (it would then show through it)
        lipv = np.flatnonzero(w_lips > 0.5)
        kdl0 = KDTree(len(lipv))
        for j, i in enumerate(lipv):
            kdl0.insert(P0[i], j)
        kdl0.balance()
        near_lip = np.array([kdl0.find(c)[2] < 0.006 if wi > 0.5 else False for c, wi in zip(P0, w_int)])
        prot = np.flatnonzero((w_lips > 0.5) | near_lip)
        kd = KDTree(len(prot))
        for j, i in enumerate(prot):
            kd.insert(P0[i], j)
        kd.balance()
        dmo = np.array([kd.find(c)[2] for c in P0])
        a, b = p["mouth_keep"]
        w = smoothstep((dmo - a) / (b - a))
        # eyes: only the lid margins (near the sculpt's lid line) and what lies on the eyeball stay free, so the lids,
        # creases and brows above them take the sculpt's own shape; the margins keep MPFB's shape for the blink
        a, b, shell = p["eye_keep"]
        for side, e in eyes_b.items():
            de = np.linalg.norm(P0 - e["c"], axis=1) / e["r"]
            loop = [lm_t[f"eye_in_{side}"]] + [lm_t[f"lid_up{int(f * 100)}_{side}"] for f in LID_FRACS] + [lm_t[f"eye_out_{side}"]]
            loop += [lm_t[f"lid_lo{int(f * 100)}_{side}"] for f in reversed(LID_FRACS)] + [lm_t[f"eye_in_{side}"]]
            loop = np.array(loop)
            dense = np.concatenate([np.linspace(loop[i], loop[i + 1], 12, endpoint=False) for i in range(len(loop) - 1)])
            kde = KDTree(len(dense))
            for j, c in enumerate(dense):
                kde.insert(c, j)
            kde.balance()
            dl = np.array([kde.find(c)[2] for c in P0])
            free = np.maximum(1 - smoothstep((dl - a) / (b - a)), 1 - smoothstep((de - 1.0) / (shell - 1.0)))
            w *= 1 - free
        # nostrils: the nose underside follows its surroundings instead of being pulled into the sculpt's nostril
        # holes (nearest-point projection crumples it there into dark, red-shaded folds)
        if nos.any():
            kdn = KDTree(int(nos.sum()))
            for j, i in enumerate(np.flatnonzero(nos)):
                kdn.insert(P0[i], j)
            kdn.balance()
            dno = np.array([kdn.find(c)[2] for c in P0])
            a, b = p["nose_keep"]
            w *= smoothstep((dno - a) / (b - a))
        w = laplacian(w[:, None], edges, np.ones(len(w)), 4)[:, 0]
        w[(w_lips > 0.5) | (w_int > 0.5)] = 0.0

        # ---- shrinkwrap onto the sculpt's outer surface
        keep_t = outer_b[tri_b].all(1)
        bvh_b = bvh_of(co_b, tri_b[keep_t])
        Pc = P0.copy()
        fixed = w > 0.98
        # the fully wrapped region goes onto the surface (iterated, smoothed within itself); everything else follows it
        # harmonically, so lips, mouth and lids keep their warped shape and only translate with their surroundings
        for it in range(p["wrap_iters"]):
            tgt = np.array([bvh_b.find_nearest(Vector(c))[0] for c in Pc])
            dn = (tgt - Pc) * fixed[:, None]
            if it < p["wrap_iters"] - 1:
                dn = laplacian(dn, edges, fixed.astype(float), 2)
            Pc = Pc + harmonic_fill(dn, fixed, edges)
        for _ in range(2):  # relax the wrapped region tangentially (even spacing), back onto the surface
            sm = laplacian(Pc, edges, fixed * 0.6, 2)
            tgt = np.array([bvh_b.find_nearest(Vector(c))[0] for c in sm])
            Pc = Pc + (tgt - Pc) * fixed[:, None]
        # the ramp between: part of the way onto the surface, once
        ramp = (w > 0) & ~fixed
        tgt = np.array([bvh_b.find_nearest(Vector(c))[0] if r else c for c, r in zip(Pc, ramp)])
        Pc = Pc + (tgt - Pc) * (w * ramp)[:, None]
        # the mouth bag must stay inside the head: where the warp carried it out through the jaw (a wide smiling
        # mouth), pull it back under the skin, smoothly
        bag = w_int > 0.5
        movable = bag & (w_lips < 0.5)
        cr_ = mouth_b["crease"]
        q = np.array([cr_[0], cr_[1] + 0.06 * float(np.linalg.norm(eyes_b["L"]["c"] - eyes_b["R"]["c"]) / 0.08), cr_[2]])

        tri_w = tris_of(sub)
        skin_t = tri_w[~bag[tri_w].all(1)]

        def bag_inside(X, surf=None):
            """Pull the mouth bag back under the skin where it pokes out: the sculpt's at rest, the wrapped head's own
            (that key's shape) on every key, where an opening jaw moves the chin and mouth corners."""
            surf = bvh_of(X, skin_t) if surf is None else surf
            push = np.zeros_like(X)
            for i in np.flatnonzero(movable):  # star test from a point inside the head behind the mouth (normals of a soup lie)
                d = X[i] - q
                L = float(np.linalg.norm(d))
                hit = surf.ray_cast(Vector(q), Vector(d / max(L, 1e-9)), 0.3)
                if hit[0] is not None and L > hit[3] - 0.004:
                    push[i] = d / L * (hit[3] - 0.004 - L)
            push = laplacian(push * movable[:, None], edges, movable.astype(float), 3) * movable[:, None]
            return X + push, float(np.linalg.norm(push, axis=1).max() * 1000)

        Pc, dbg["bag_pushed_mm"] = bag_inside(Pc, bvh_b)

        def key_bag(X):
            """Keys keep the rest's bag push (pushing again per key moved the bag rim left behind the lips once the
            bag itself is dropped, and folded the inner lip out); with the whole bag kept, each key pushes its own."""
            return X if p["bag_keep_rings"] < 3 else bag_inside(X)[0]
        disp = Pc - P0
        np.savez_compressed(dbg_dir / "wrap_debug.npz", co_b=co_b, P0=P0, Pc=Pc, w=w, lips=w_lips, interior=w_int, edges=edges)
        dist_after = np.array([bvh_b.find_nearest(Vector(c))[3] for c in Pc])
        dbg["wrap"] = {"verts": len(Pc), "mean_disp_mm": float(np.linalg.norm(disp, axis=1).mean() * 1000),
                       "max_disp_mm": float(np.linalg.norm(disp, axis=1).max() * 1000),
                       "wrapped_off_surface_mm_p95": float(np.percentile(dist_after[w > 0.95], 95) * 1000)}

        if lid_pass == p["lid_iters"]:
            break
        dbg[f"lid_error_deg_{lid_pass}"] = lid_correct(sub, rest_surface(Pc), eyes_b, lm_b, lm_t, p["lid_gain"], extra=p["lid_extra_deg"])
    dbg["lid_error_deg_final"] = lid_correct(sub, rest_surface(Pc), eyes_b, lm_b, None, 0.0, extra=p["lid_extra_deg"])

    # ---- the wrapped head object: rest + keys (face units with the same displacement), composites
    Pc = clear_eyes(Pc, eyes_b)
    sub.vertices.foreach_set("co", Pc.ravel())
    sub.update()
    head = bpy.data.objects.new("wrap_head_final", sub)
    bpy.context.scene.collection.objects.link(head)
    att = sub.attributes.new("wrap_w", "FLOAT", "POINT")
    att.data.foreach_set("value", w.astype(np.float32))
    seal = subco.get("expr_mouth-compression")
    if seal is not None and p["rest_seal"]:
        Pc = clear_eyes(Pc + p["rest_seal"] * (seal - P0), eyes_b)
        sub.vertices.foreach_set("co", Pc.ravel())
        sub.update()
    head.shape_key_add(name="Basis", from_mix=False)
    unit_d = {}
    for k, co in subco.items():
        if k == "rest":
            continue
        dv = co - P0
        if np.abs(dv).max() < 1e-5:
            continue
        unit_d[k] = dv
        if AK:  # the ARKit rig keeps only its controls: the units are composed below, not saved as keys
            continue
        kb = head.shape_key_add(name=k, from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dv), eyes_b).ravel())
        kb.value = 0.0
    kdla = KDTree(int((w_lips > 0.5).sum()))
    for j, i in enumerate(np.flatnonzero(w_lips > 0.5)):
        kdla.insert(Pc[i], j)
    kdla.balance()
    d_lips_all = np.array([kdla.find(c)[2] for c in Pc])
    # kit unit: the lower lip tucked up and back (for F), lower lip and a falloff into the chin below it
    poly = mouth_b["crease_poly"]
    below = Pc[:, 2] < np.polyval(poly, Pc[:, 0])
    low_lip = (w_lips > 0.5) & below
    if low_lip.any():
        kdl = KDTree(int(low_lip.sum()))
        for j, i in enumerate(np.flatnonzero(low_lip)):
            kdl.insert(Pc[i], j)
        kdl.balance()
        dl = np.array([kdl.find(c)[2] for c in Pc])
        wt = (1 - smoothstep(dl / 0.007)) * (Pc[:, 2] < np.polyval(poly, Pc[:, 0]) + 0.001)
        wt = laplacian(wt[:, None], edges, np.ones(len(wt)), 3)[:, 0]
        s_ = float(np.linalg.norm(eyes_b["L"]["c"] - eyes_b["R"]["c"]) / 0.08)
        tuck = np.zeros_like(Pc)
        tuck[:, 2] = 0.0024 * s_ * wt
        tuck[:, 1] = 0.0030 * s_ * wt
        unit_d["kit_lip_tuck"] = tuck
        kb = head.shape_key_add(name="kit_lip_tuck", from_mix=False)
        kb.data.foreach_set("co", clear_eyes(Pc + tuck, eyes_b).ravel())
        kb.value = 0.0
    # kit units: the mouth corners drawn in toward the middle (kit_corner_in) and down onto the lip line
    # (kit_corner_flat). Wrapped onto a wide smiling mouth, MPFB's corners sit far out and up the smile; its own
    # units (clamped to the warp's stretch) barely move them, so a relaxed or puckered mouth kept lip-coloured
    # tails up into the cheeks. At 1 the corners move in by a quarter of the mouth's half width / down to the
    # lips' middle height; the lips and the skin within ~1 cm of them follow, fading toward the middle.
    lpc = Pc[w_lips > 0.5]
    tail_m = np.zeros(len(Pc))
    corner_z = np.zeros(len(Pc))
    if len(lpc):
        mxc = float(np.median(lpc[:, 0]))
        zmid = float(np.median(lpc[np.abs(lpc[:, 0] - mxc) < 0.004][:, 2]))
        cL, cR = lpc[np.argmax(lpc[:, 0])], lpc[np.argmin(lpc[:, 0])]
        hwc = float(cL[0] - cR[0]) / 2
        fall = 1 - smoothstep((d_lips_all - p["corner_in_fall"][0]) / (p["corner_in_fall"][1] - p["corner_in_fall"][0]))
        for nm_ in ("kit_corner_in", "kit_corner_flat"):
            dd = np.zeros_like(Pc)
            for cpt in (cL, cR):
                sd = 1.0 if cpt[0] > mxc else -1.0
                frac = np.clip((Pc[:, 0] - mxc) * sd / hwc, 0, 1.3) * ((Pc[:, 0] - mxc) * sd > 0)
                wt = smoothstep(frac) * fall
                if nm_ == "kit_corner_in":
                    dd[:, 0] += -sd * 0.25 * hwc * wt
                else:
                    dd[:, 2] += (zmid - cpt[2]) * wt
            dd = laplacian(dd, edges, np.ones(len(Pc)), 10)
            unit_d[nm_] = dd
            kb = head.shape_key_add(name=nm_, from_mix=False)
            kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd), eyes_b).ravel())
            kb.value = 0.0
        # kit unit: the sculpt's smile unwound (kit_seam_flat). The lips' meeting line rises toward the corners into
        # the smile's tails; at 1 every point around the mouth (lips, tails and the cheek crease beside them, out
        # past the corners) drops by that rise at its x, so the line runs level, fading by height from the line
        sw_ = float(np.linalg.norm(eyes_b["L"]["c"] - eyes_b["R"]["c"]) / 0.08)
        # the line: per x, the middle height of the lip band (the wrapped lips, tails included)
        xb_ = np.linspace(cR[0], cL[0], 23)
        mb_ = []
        for xx in xb_:
            m_ = np.abs(lpc[:, 0] - xx) < 0.05 * hwc
            mb_.append((lpc[m_, 2].max() + lpc[m_, 2].min()) / 2 if m_.sum() > 2 else np.nan)
        mb_ = np.array(mb_)
        ok_ = ~np.isnan(mb_)
        mb_ = np.interp(xb_, xb_[ok_], mb_[ok_])
        mb_ = np.convolve(np.pad(mb_, 2, mode="edge"), np.ones(5) / 5, "valid")
        xq = np.clip(Pc[:, 0], cR[0], cL[0])
        line_ = np.interp(xq, xb_, mb_)
        rise = line_ - float(np.interp(mxc, xb_, mb_))
        zs_ = np.abs(Pc[:, 2] - line_)
        dbg["seam_rise_mm"] = np.round(1000 * (mb_ - np.interp(mxc, xb_, mb_)), 1).tolist()
        v0, v1 = p["seam_fall"]
        vf = 1 - smoothstep((zs_ - v0 * sw_) / ((v1 - v0) * sw_))
        hf = 1 - smoothstep((np.abs(Pc[:, 0] - mxc) / hwc - 1.25) / 0.6)
        ff = 1 - smoothstep((Pc[:, 1] - lpc[:, 1].min() - 0.03 * sw_) / (0.015 * sw_))  # the face's front, not the nape
        dd = np.zeros_like(Pc)
        dd[:, 2] = -rise * vf * hf * ff
        dd = laplacian(dd, edges, np.ones(len(Pc)), 6)
        unit_d["kit_seam_flat"] = dd
        kb = head.shape_key_add(name="kit_seam_flat", from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd), eyes_b).ravel())
        kb.value = 0.0
        # kit unit: the mouth narrowed toward its middle (kit_mouth_narrow), the tails pressed in with the lips
        # rather than slid in whole (they kept their length and stuck out of a pucker as flaps). At 1 the mouth
        # and the skin around it are half as wide; fades as kit_seam_flat does, and with distance from the lips
        dd = np.zeros_like(Pc)
        dd[:, 0] = -0.5 * (np.clip(Pc[:, 0], cR[0] - 0.3 * hwc, cL[0] + 0.3 * hwc) - mxc) * vf * ff * fall
        dd = laplacian(dd, edges, np.ones(len(Pc)), 6)
        unit_d["kit_mouth_narrow"] = dd
        # kit unit: the cheeks raised (kit_cheek_raise) for a broad smile: the cheek apples below each eye lift 4 mm
        # and come forward 1.5 mm, pushing the lower lids up a little (a squint), fading by 25 mm
        dd2 = np.zeros_like(Pc)
        for e_ in eyes_b.values():
            ap = np.array([e_["c"][0] + (0.004 * sw_ if e_["c"][0] > mxc else -0.004 * sw_), 0.0, e_["c"][2] - 0.026 * sw_])
            dxz = np.hypot(Pc[:, 0] - ap[0], Pc[:, 2] - ap[2])
            wc_ = (1 - smoothstep(dxz / (0.025 * sw_))) * (Pc[:, 1] < e_["c"][1] + 0.005 * sw_)
            dd2[:, 2] += 0.004 * sw_ * wc_
            dd2[:, 1] -= 0.0015 * sw_ * wc_
        dd2 = laplacian(dd2, edges, np.ones(len(Pc)), 8)
        unit_d["kit_cheek_raise"] = dd2
        kb = head.shape_key_add(name="kit_cheek_raise", from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd2), eyes_b).ravel())
        kb.value = 0.0
        # kit unit: the lips thinned toward their meeting line (kit_lip_thin; built only when a composite uses it, so
        # other wraps build as before). MPFB's lips wrapped onto an open grin span the sculpt's lips and teeth: closed,
        # they read as a swollen band. At 1 the upper lip's height shrinks by lip_thin[0] and the lower's by
        # lip_thin[1]; the skin above and below follows by the lip's full shrink, fading over lip_thin[2]
        uses_thin = any("kit_lip_thin" in m_ for m_ in list((p.get("composites") or {}).values()) + [p.get("neutral") or {}])
        if uses_thin:
            lt_ = p.get("lip_thin") or (0.5, 0.3, 0.012)
            top_, bot_ = [], []
            for xx in xb_:
                m_ = np.abs(lpc[:, 0] - xx) < 0.05 * hwc
                top_.append(lpc[m_, 2].max() if m_.sum() > 2 else np.nan)
                bot_.append(lpc[m_, 2].min() if m_.sum() > 2 else np.nan)
            top_, bot_ = np.array(top_), np.array(bot_)
            ok2 = ~np.isnan(top_)
            zc_b = np.polyval(poly, xb_)
            hu_b = np.maximum(np.interp(xb_, xb_[ok2], top_[ok2]) - zc_b, 0)
            hl_b = np.maximum(zc_b - np.interp(xb_, xb_[ok2], bot_[ok2]), 0)
            zc_ = np.polyval(poly, xq)
            hu_, hl_ = np.interp(xq, xb_, hu_b), np.interp(xq, xb_, hl_b)
            r_ = Pc[:, 2] - zc_
            fd_ = lt_[2] * sw_
            dz_ = np.where(r_ > 0, -lt_[0] * np.minimum(r_, hu_) * (1 - smoothstep((r_ - hu_) / fd_)),
                           lt_[1] * np.minimum(-r_, hl_) * (1 - smoothstep((-r_ - hl_) / fd_)))
            dd3 = np.zeros_like(Pc)
            dd3[:, 2] = dz_ * hf * ff
            dd3 = laplacian(dd3, edges, np.ones(len(Pc)), 6)
            dbg["lip_thin_mm"] = [round(1000 * float(np.median(hu_b)), 1), round(1000 * float(np.median(hl_b)), 1)]
            unit_d["kit_lip_thin"] = dd3
            kb = head.shape_key_add(name="kit_lip_thin", from_mix=False)
            kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd3), eyes_b).ravel())
            kb.value = 0.0
        # kit unit: the lower lip drawn in toward the middle (kit_lower_round; built only when a composite uses it),
        # lower_round[0] of its offset from the middle at its top and lower_round[1] at its bottom, so closed it is
        # no wider than the upper lip and its ends round off instead of ending square; the skin below follows
        # (fading over lower_round[2]) and the drawing-in fades out 2 mm above the meeting line
        uses_round = any("kit_lower_round" in m_ for m_ in list((p.get("composites") or {}).values()) + [p.get("neutral") or {}])
        if uses_round:
            lr_ = p.get("lower_round") or (0.05, 0.3, 0.01)
            zc_r = np.polyval(poly, xq)
            bot_r = []
            for xx in xb_:
                m_ = (np.abs(lpc[:, 0] - xx) < 0.05 * hwc) & (lpc[:, 2] < np.polyval(poly, xx))
                bot_r.append(lpc[m_, 2].min() if m_.sum() > 2 else np.nan)
            bot_r = np.array(bot_r)
            okr = ~np.isnan(bot_r)
            hl_r = np.maximum(np.polyval(poly, xb_) - np.interp(xb_, xb_[okr], bot_r[okr]), 1e-4)
            hl_v = np.interp(xq, xb_, hl_r)
            dn = (zc_r - Pc[:, 2]) / hl_v  # 0 at the meeting line, 1 at the lip's bottom
            k_ = lr_[0] + (lr_[1] - lr_[0]) * np.clip(dn, 0, 1)
            k_ = np.where(dn < 0, lr_[0] * (1 - smoothstep(-dn * hl_v / 0.002)), k_)
            k_ = k_ * (1 - smoothstep(np.maximum(dn - 1, 0) * hl_v / (lr_[2] * sw_)))
            dd4 = np.zeros_like(Pc)
            dd4[:, 0] = -(np.clip(Pc[:, 0], cR[0] - 0.3 * hwc, cL[0] + 0.3 * hwc) - mxc) * k_ * ff * hf
            dd4 = laplacian(dd4, edges, np.ones(len(Pc)), 6)
            unit_d["kit_lower_round"] = dd4
            kb = head.shape_key_add(name="kit_lower_round", from_mix=False)
            kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd4), eyes_b).ravel())
            kb.value = 0.0
        # kit unit: the lips filled out forward (kit_lip_full; built only when a composite uses it), the upper lip
        # lip_full[0] m and the lower lip_full[1] m at their middles, fading to nothing at their borders (the lips'
        # weight smoothed 8 passes), so closed they keep a lip's volume and a shaded border instead of lying flat in
        # the beard
        uses_full = any("kit_lip_full" in m_ for m_ in list((p.get("composites") or {}).values()) + [p.get("neutral") or {}])
        if uses_full:
            lf_ = p.get("lip_full") or (0.0015, 0.002)
            sm_ = laplacian((w_lips > 0.5).astype(float)[:, None], edges, np.ones(len(Pc)), 8)[:, 0]
            bl_ = smoothstep(np.clip((sm_ - 0.5) * 2.5, 0, 1))
            up_ = Pc[:, 2] > np.polyval(poly, Pc[:, 0])
            dd5 = np.zeros_like(Pc)
            dd5[:, 1] = -np.where(up_, lf_[0], lf_[1]) * bl_ * ff
            dd5 = laplacian(dd5, edges, np.ones(len(Pc)), 4)
            unit_d["kit_lip_full"] = dd5
            kb = head.shape_key_add(name="kit_lip_full", from_mix=False)
            kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd5), eyes_b).ravel())
            kb.value = 0.0
        # the tails and the cheek creases beside the corners (rest positions), covered by skin colour on O
        fr_ = np.abs(Pc[:, 0] - mxc) / hwc
        corner_z = smoothstep((fr_ - 0.75) / 0.15)
        t0_, t1_ = p["tail_cover"]
        tail_m = (smoothstep((fr_ - t0_) / 0.15) * (1 - smoothstep((fr_ - t1_) / 0.3)) * ff
                  * (1 - smoothstep((zs_ - 0.018 * sw_) / (0.012 * sw_))))
        kb = head.shape_key_add(name="kit_mouth_narrow", from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dd), eyes_b).ravel())
        kb.value = 0.0
    # inner lips: lip vertices hidden from the front at rest (behind the other lip or turned in)
    lipv = np.flatnonzero(w_lips > 0.5)
    bvh_r = bvh_of(Pc, skin_t)  # skin and lips only: the mouth bag sits in front of the lower lip in places
    hidden = np.zeros(len(Pc), bool)
    for i in lipv:
        o_ = Vector(Pc[i] + np.array([0.0, -0.0004, 0.0]))
        hit = bvh_r.ray_cast(o_, Vector((0.0, -1.0, 0.0)), 0.05)
        hidden[i] = hit[0] is not None
    ilm = laplacian(hidden.astype(float)[:, None], edges, np.ones(len(Pc)), 2)[:, 0]
    ilm = np.clip(ilm * 1.5, 0, 1) * (w_lips > 0.3)
    # ... never pass the visible lip in front of them vertically on the mouth keys (MPFB's open moves the inner
    # lower lip further than the outer one on a mouth wrapped this wide: it rolled out below it as a tab on the chin)
    seen_l = np.flatnonzero((w_lips > 0.5) & ~hidden)
    kdv_ = KDTree(len(seen_l))
    for j, i in enumerate(seen_l):
        kdv_.insert(Pc[i], j)
    kdv_.balance()
    il_idx = np.flatnonzero(ilm > 0)
    il_nn = np.array([seen_l[kdv_.find(Pc[i])[1]] for i in il_idx], int)
    comps = dict(COMPOSITES)
    comps.update(p.get("composites") or {})  # a character's own composites (e.g. Bram's visemes, closed from his grin)
    if p["source_smiles"]:
        comps["neutral"] = p.get("neutral") or NEUTRAL
    guard = ()
    if AK:  # the ARKit keys replace the 5:4:7k composites, whose names become mixes of them (5:4:15a, 5:4:15g);
        # each is a composite over its units, so it takes the same correctives; the blinks are the kit blink's sides
        from . import blender_arkit as BA

        ak_mix = {n_: dict(AK["mixes"].get(n_) or {"fu_" + n_: 1.0}) for n_ in M["arkit"]}
        for n_ in ("eyeBlinkLeft", "eyeBlinkRight"):
            if n_ not in AK["mixes"]:
                ak_mix[n_] = {"kit_blink_" + n_[8]: 1.0}
        comps = ({"neutral": comps["neutral"]} if "neutral" in comps else {}) | ak_mix
        guard = tuple(AK.get("guard") or BA.GUARD)
    # blink: the lids turned about the eyeball over the measured opening (MPFB's closure unit, driven past 1 to
    # cover the sculpt's taller opening, slid the whole lid and brow down into a puffy sheet)
    unit_d["kit_blink"], lid_mask, lid_edge = sweep_blink(sub, Pc, eyes_b, **p["blink_sweep"])
    mid_x = float((eyes_b["L"]["c"][0] + eyes_b["R"]["c"][0]) / 2)
    if AK:  # each eye's blink on its own (eyeBlinkLeft / Right), each cheek's raise
        for u_ in ("kit_blink", "kit_cheek_raise"):
            if u_ in unit_d:
                unit_d[u_ + "_L"] = unit_d[u_] * (Pc[:, 0] > mid_x)[:, None]
                unit_d[u_ + "_R"] = unit_d[u_] * (Pc[:, 0] <= mid_x)[:, None]
    Qb, Tb = subdiv_eval(sub, clear_eyes(Pc + unit_d["kit_blink"], eyes_b))
    dbg["blink"] = {}
    for sd, e in eyes_b.items():
        n_ = []
        for yaw in (-0.35, 0.0, 0.35):
            cy, sy = math.cos(yaw), math.sin(yaw)
            Rz = np.array([[cy, -sy, 0], [sy, cy, 0], [0, 0, 1]])
            n_.append(len(visible_opening(bvh_of((Qb - e["c"]) @ Rz.T + e["c"], Tb), e["c"], e["r"])))
        dbg["blink"][sd] = n_
    lip_near = np.zeros(len(Pc), bool)
    kdlp = KDTree(int((w_lips > 0.5).sum()))
    for j, i in enumerate(np.flatnonzero(w_lips > 0.5)):
        kdlp.insert(Pc[i], j)
    kdlp.balance()
    d_lips = np.array([kdlp.find(c)[2] for c in Pc])
    lip_near = d_lips < p["unfold_reach"]
    dbg["unfold"] = {}
    lp_ = Pc[w_lips > 0.5]
    def hold_of(a_, b_, keep_):
        h_ = np.ones(len(Pc))
        for cpt in (lp_[np.argmax(lp_[:, 0])], lp_[np.argmin(lp_[:, 0])]):
            dc = np.linalg.norm(Pc - cpt, axis=1)
            h_ = np.minimum(h_, keep_ + (1 - keep_) * smoothstep((dc - a_) / (b_ - a_)))
        return h_

    a_, b_, keep_ = p["corner_hold"]
    corner_hold = hold_of(a_, b_, keep_)
    hold_k = {k_: hold_of(*v_) for k_, v_ in p["corner_hold_by_key"].items()}
    hold_p = {k_: hold_of(*v_) for k_, v_ in p["part_hold_by_key"].items()}
    lowlip_w = np.zeros(len(Pc))
    if p.get("lip_relax"):  # the lower lip (below the meeting line) and the skin just round it
        lowlip_w = ((w_lips > 0.3) & (Pc[:, 2] < np.polyval(mouth_b["crease_poly"], Pc[:, 0]))).astype(float)
        lowlip_w = np.clip(laplacian(lowlip_w[:, None], edges, np.ones(len(Pc)), 3)[:, 0] * 1.5, 0, 1)
    key_dv = {}
    for name, mix in comps.items():
        if not any(k in unit_d for k in mix):  # a control with no skin motion (tongueOut moves only the tongue)
            kb = head.shape_key_add(name=name, from_mix=False)
            kb.value = 0.0
            key_dv[name] = np.zeros_like(Pc)
            continue
        dv = sum(v * unit_d[k] for k, v in mix.items() if k in unit_d and k != "kit_seam_flat")
        dv = dv + np.zeros_like(Pc)
        if name in p["corner_hold_keys"]:  # the corners stay sealed as the mouth opens (opened, MPFB's inner
            # lip unrolls out of the sculpt's deep smile corners as fins below them)
            dv = dv * hold_k.get(name, corner_hold)[:, None]
        if name in hold_p:  # the lips part only away from the corners (see part_hold_by_key)
            for u_ in p["part_units"]:
                if u_ in mix and u_ in unit_d:
                    dv = dv - mix[u_] * unit_d[u_] * (1 - hold_p[name])[:, None]
        if "kit_seam_flat" in mix and "kit_seam_flat" in unit_d:  # the unwound smile moves the corners too
            dv = dv + mix["kit_seam_flat"] * unit_d["kit_seam_flat"]
        if name in p["corner_smooth_keys"]:  # corners drawn in fold a little: their motion is smoothed there
            wc = np.clip((1 - corner_hold) / (1 - keep_), 0, 1)
            dv = laplacian(dv, edges, wc, p["corner_smooth"])
        if (name.startswith("viseme_") or name in guard) and len(il_idx):  # inner lips never pass the outer lip vertically
            dz_i, dz_o = dv[il_idx, 2], dv[il_nn, 2]
            dz_c = np.maximum(dz_i, dz_o)  # an inner lip lower than its outer lip shows (above it, it is hidden)
            dv = dv.copy()
            dv[il_idx, 2] = dz_i + (dz_c - dz_i) * ilm[il_idx]
        if name in p["corner_relax_keys"]:  # the opened corners' web (MPFB's inner lip, held at the corners, rolled out
            # as flaps there): the surface is relaxed around each corner
            wc = np.clip((1 - corner_hold) / (1 - keep_), 0, 1)
            dv = laplacian(Pc + dv, edges, wc, p["corner_relax"]) - Pc
        if "kit_mouth_narrow" in mix:  # the smile's cheek creases, drawn in, fold over: the surface itself is
            # relaxed there (as the tails are covered, see tail_cover), so a pucker leaves smooth cheeks
            dv = laplacian(Pc + dv, edges, tail_m, p["narrow_relax"]) - Pc
        # (a narrowed mouth folds the drawn-in cheek creases over as well, further out)
        # (the opened visemes' corners and the lower lip's middle fold over too: more passes, further out)
        reach_ = p["narrow_unfold_reach"] if "kit_mouth_narrow" in mix else (p["open_unfold_reach"] if name in p["corner_relax_keys"] else p["unfold_reach"])
        reach_ = (p.get("unfold_reach_by_key") or {}).get(name, reach_)
        dv, dbg["unfold"][name] = unfold(Pc, dv, skin_t, edges, d_lips < reach_, iters=p["unfold_iters"],
                                         relax=name in p["unfold_relax_keys"])
        if (p.get("lip_relax") or {}).get(name):  # the lower lip's outline smoothed (a wide grin's lower lip,
            # opened, showed as lumps under the teeth): its surface is relaxed
            dv = laplacian(Pc + dv, edges, lowlip_w, int(p["lip_relax"][name])) - Pc
        key_dv[name] = dv
        kb = head.shape_key_add(name=name, from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + dv), eyes_b).ravel())
        kb.value = 0.0
    corr_r = np.zeros_like(Pc)
    if AK and AK.get("rest_close") and AK.get("seal") and "jawOpen" in key_dv:  # the rest's parted lips closed (a key
        # folded into the rest below): the sealing of mouthClose measured at rest, open gaps only
        corr_r, dbg["arkit_rest_close"] = BA.seal_close(Pc, key_dv["jawOpen"], w_lips, ~hidden, mouth_b["crease_poly"], mxc, hwc, d_lips,
                                                        edges, laplacian, smoothstep, AK["seal"], at=np.zeros_like(Pc), close_only=True)
        corr_r = float(AK["rest_close"]) * corr_r
        kb = head.shape_key_add(name="rest_close", from_mix=False)
        kb.data.foreach_set("co", clear_eyes(key_bag(Pc + corr_r), eyes_b).ravel())
        kb.value = 0.0
    if AK and AK.get("seal") and "jawOpen" in key_dv and "mouthClose" in key_dv:  # jawOpen + mouthClose seals the lips
        key_dv["mouthClose"], dbg["arkit_seal"] = BA.seal_close(Pc, key_dv["jawOpen"], w_lips, ~hidden, mouth_b["crease_poly"], mxc, hwc,
                                                               d_lips, edges, laplacian, smoothstep, AK["seal"], at=key_dv["jawOpen"] + corr_r)
        for _ in range(int(AK.get("seal_iters") or 0)):  # 5:4:15s: the residual slits (the smoothing across x under-closed
            # the gaps beside overlapped bins) closed again, open gaps only
            c2_, info2_ = BA.seal_close(Pc, key_dv["jawOpen"], w_lips, ~hidden, mouth_b["crease_poly"], mxc, hwc, d_lips, edges, laplacian,
                                        smoothstep, AK["seal"], at=key_dv["jawOpen"] + corr_r + key_dv["mouthClose"], close_only=True)
            key_dv["mouthClose"] = key_dv["mouthClose"] + c2_
            dbg["arkit_seal"]["after_mm"] = info2_["after_mm"]
        if AK.get("seal_unfold"):  # the sealed sum folded the lower lip over: unfold the sum, keep the difference
            reach_ = (p.get("unfold_reach_by_key") or {}).get("jawOpen", p["open_unfold_reach"])
            tot_, dbg["arkit_seal"]["unfold"] = unfold(Pc, key_dv["jawOpen"] + key_dv["mouthClose"], skin_t, edges, d_lips < reach_,
                                                      iters=int(AK["seal_unfold"]))
            key_dv["mouthClose"] = tot_ - key_dv["jawOpen"]
        head.data.shape_keys.key_blocks["mouthClose"].data.foreach_set("co", clear_eyes(key_bag(Pc + key_dv["mouthClose"]), eyes_b).ravel())
    for gname in ("wrap_lips", "wrap_interior"):
        vg = head.vertex_groups.new(name=gname)
        arr = w_lips if gname == "wrap_lips" else w_int
        for lv in np.unique(np.round(arr[arr > 0.01] * 20) / 20):
            vg.add(np.flatnonzero(np.round(arr * 20) / 20 == lv).tolist(), float(lv), "REPLACE")

    # ---- bake the sculpt's colour, roughness and normal onto the wrapped UVs
    orig_mats = list(hd.data.materials)
    tmp = bpy.data.materials.new("wrap_target")
    tmp.use_nodes = True
    head.data.materials.append(tmp)

    # bake source: the sculpt without its carved eye sockets (their painted whites would land on the lids)
    src_b = hd.copy()
    src_b.data = hd.data.copy()
    bpy.context.scene.collection.objects.link(src_b)
    bm_ = bmesh.new()
    bm_.from_mesh(src_b.data)
    bm_.verts.ensure_lookup_table()
    mwb = np.array(hd.matrix_world)
    dead = []
    for f in bm_.faces:
        cc = np.array(f.calc_center_median())
        cw = mwb[:3, :3] @ cc + mwb[:3, 3]
        if any(np.linalg.norm(cw - e["c"]) < 0.995 * e["r"] for e in eyes_b.values()):
            dead.append(f)
    bmesh.ops.delete(bm_, geom=dead, context="FACES")
    bm_.to_mesh(src_b.data)
    bm_.free()
    hd_full, hd = hd, src_b

    def bake_input(name, size, cs):
        hd.data.materials.clear()
        for m in orig_mats:
            hd.data.materials.append(emit_copy(m, name))
        return bake(head, hd, "EMIT", size, p, colorspace=cs)

    col = bake_input("Base Color", p["bake_size"], "sRGB")
    rough = bake_input("Roughness", p["normal_size"], "Non-Color")
    hd.data.materials.clear()
    for m in orig_mats:
        hd.data.materials.append(m)
    nrm = bake(head, hd, "NORMAL", p["normal_size"], p, colorspace="Non-Color")
    dbg["normal_clamped_px"] = clamp_normals(nrm, p["normal_zmin"])
    hd = hd_full
    bpy.data.objects.remove(src_b, do_unlink=True)
    col.name, rough.name, nrm.name = "wrap_color", "wrap_rough", "wrap_normal"
    if p.get("skin_gain"):  # 5:4:15u: the baked colour (as stored, sRGB) times a per-channel gain, so the wrapped
        # head's skin renders as the cast stills head's (the wrap's own shading read darker and more orange)
        px_ = np.empty(len(col.pixels), np.float32)
        col.pixels.foreach_get(px_)
        px_ = px_.reshape(-1, 4)
        px_[:, :3] = np.clip(px_[:, :3] * np.array(p["skin_gain"], np.float32), 0, 1)
        col.pixels.foreach_set(px_.ravel())
        col.update()
    if p.get("under_lip_clone"):  # 5:4:15w: the stubble and the groove's shade under the lower lip, from below
        t_, b_, s_, g_ = (float(v) for v in p["under_lip_clone"])
        dbg["under_lip_clone_texels"] = under_lip_clone(sub, Pc, lm_b, col, t_, b_, s_, g_)
    head.data.materials.clear()
    # the closed lid: its own skin colour (sampled just past the turned band) over the baked lash paint and margin
    lidm = lid_mask
    lids = lid_paint(sub, Pc, eyes_b, col, w)
    # ... filled in harmonically from the skin all round the mask (a flat colour read as a pale patch with an edge:
    # the lid skin is paler than the cheek below and the temple beside it)
    vcl = vertex_uv_colour(sub, col)
    vcl = np.where(vcl <= 0.04045, vcl / 12.92, ((vcl + 0.055) / 1.055) ** 2.4)
    lidcol = harmonic_fill(clean_ring(vcl, lidm < 0.02, lidm > 0.02, edges), lidm < 0.02, edges, iters=1500) * p["lid_tone"]
    if p.get("lid_tint"):  # 5:4:15v: the skin's hue round each eye at the lid's own luminance
        lidcol, dbg["lid_tint"] = tint_lid(lidcol, vcl, Pc, eyes_b, lidm, p["lid_tint"], mid_x)
    lca = sub.attributes.new("wrap_lid_col", "FLOAT_COLOR", "POINT")
    lca.data.foreach_set("color", np.concatenate([lidcol, np.ones((len(lidcol), 1))], 1).astype(np.float32).ravel())
    lidc = np.median(lidcol[lidm > 0.5], axis=0)
    dbg["lid_cover"] = {"verts": int((lidm > 0.5).sum()), "colour": [round(float(c), 3) for c in lidc]}
    mza = sub.attributes.new("wrap_mouth", "FLOAT", "POINT")
    mza.data.foreach_set("value", (1 - smoothstep((d_lips - 0.012) / 0.012)).astype(np.float32))
    lsh = sub.attributes.new("wrap_lash", "FLOAT", "POINT")
    if p.get("lash_seam"):  # 5:4:15v: the drawn lash line where the closed lids visibly meet
        lash_w_, dbg["lash_seam_pts"] = seam_lash(sub, Pc, unit_d["kit_blink"], eyes_b, edges, float(p["lash_seam"]))
        lsh.data.foreach_set("value", lash_w_.astype(np.float32))
    else:
        lsh.data.foreach_set("value", np.clip(lid_edge / max(float(np.percentile(lid_edge[lid_edge > 0.05], 90)) if (lid_edge > 0.05).any() else 1.0, 1e-3), 0, 1).astype(np.float32) ** 1.5)
    lwa = sub.attributes.new("wrap_lipw", "FLOAT", "POINT")
    # (at the corners, past 0.75 mouth half-widths, the opened visemes fold the lip's held corner over: its back
    # showed as pale lip flaps when lip, as thin dark hooks when mouth-dark; as those visemes cover the corners'
    # paint (open_tail_cover), seen from behind it shows as that cover)
    lwa.data.foreach_set("value", (np.clip(w_lips * 2 - 0.5, 0, 1) * (1 - corner_z) + corner_z).astype(np.float32))
    la = sub.attributes.new("wrap_lid", "FLOAT", "POINT")
    la.data.foreach_set("value", lidm.astype(np.float32))
    if p.get("lid_rim"):  # the lid margins round the open eye in the lid skin's colour (`lid_rim[0]` eye radii out
        # from the eyeball's centre, in front of it), with no subsurface scattering: MPFB's rounded margins took the
        # sculpt's pink inner-lid paint and glowed pink through the thin lid
        rim = np.zeros(len(Pc))
        for e in eyes_b.values():
            de = np.linalg.norm(Pc - e["c"], axis=1) / e["r"]
            rim = np.maximum(rim, ((de > 1.0) & (de < float(p["lid_rim"][0])) & (Pc[:, 1] < e["c"][1])).astype(float))
        rim = np.clip(laplacian(rim[:, None], edges, np.ones(len(Pc)), 2)[:, 0] * 1.5, 0, 1)
        lids = np.maximum(lids, rim)
        # ... and a dark lash line along the upper lid's margin (the skin nearest the eyeball at each azimuth and
        # lid_rim[2] eye radii past it), in the lid colour times lid_rim[1]: open or closed, the lid's edge carries it
        ll_ = np.zeros(len(Pc))
        for e in eyes_b.values():
            de = np.linalg.norm(Pc - e["c"], axis=1) / e["r"]
            q_ = (Pc - e["c"]) / e["r"]
            up_ = (q_[:, 2] > -0.1) & (Pc[:, 1] < e["c"][1]) & (de > 1.0) & (de < 1.6)
            az_ = np.arctan2(q_[:, 2], q_[:, 0])
            bins_ = np.linspace(-0.3, np.pi + 0.3, 40)
            mn_ = np.full(len(bins_), np.nan)
            for k_ in range(len(bins_) - 1):
                m_ = up_ & (az_ >= bins_[k_]) & (az_ < bins_[k_ + 1])
                if m_.any():
                    mn_[k_] = de[m_].min()
            okb = ~np.isnan(mn_)
            edge_ = np.interp(az_, bins_[okb], mn_[okb])  # the margin: the ring nearest the eyeball at each azimuth
            ll_ = np.maximum(ll_, (1 - smoothstep((de - edge_) / float(p["lid_rim"][2]))) * up_ * smoothstep((q_[:, 2] + 0.1) / 0.3))
        ll_ = laplacian(ll_[:, None], edges, np.ones(len(Pc)), 1)[:, 0]
        lidcol = lidcol * (1 - ll_[:, None] * (1 - float(p["lid_rim"][1])))
        lca.data.foreach_set("color", np.concatenate([lidcol, np.ones((len(lidcol), 1))], 1).astype(np.float32).ravel())
        dbg["lash_line_verts"] = int((ll_ > 0.5).sum())
        dbg["lid_rim_verts"] = int((rim > 0.5).sum())
    ls_ = sub.attributes.new("wrap_lidpaint", "FLOAT", "POINT")
    ls_.data.foreach_set("value", lids.astype(np.float32))
    dbg["lid_paint_verts"] = int((lids > 0.5).sum())
    nosm, nosc, stm, stc = nostril_cover(sub, w_nos, col, w_lips, p.get("nose_plain"))
    dbg["nostril_cover"] = [int((nosm > 0.5).sum()), [round(float(v), 3) for v in nosc], int((stm > 0.5).sum())]
    sta_ = sub.attributes.new("wrap_nosfix", "FLOAT", "POINT")
    sta_.data.foreach_set("value", stm.astype(np.float32))
    na_ = sub.attributes.new("wrap_nos", "FLOAT", "POINT")
    na_.data.foreach_set("value", nosm.astype(np.float32))
    # their bake is the sculpt's skin or teeth paint wherever they sat, a block of another colour when A, E or M
    # rolls them out: they take the colour of the visible lip vertex nearest each
    vc_ = vertex_uv_colour(sub, col)
    vc_ = np.where(vc_ <= 0.04045, vc_ / 12.92, ((vc_ + 0.055) / 1.055) ** 2.4)
    ilcol = vc_.copy()
    ilcol[il_idx] = vc_[il_nn]
    ilc = np.median(vc_[seen_l], axis=0)
    ica = sub.attributes.new("wrap_inlip_col", "FLOAT_COLOR", "POINT")
    ica.data.foreach_set("color", np.concatenate([ilcol, np.ones((len(ilcol), 1))], 1).astype(np.float32).ravel())
    ia_ = sub.attributes.new("wrap_inlip", "FLOAT", "POINT")
    ia_.data.foreach_set("value", ilm.astype(np.float32))
    dbg["inner_lip"] = [int(hidden.sum()), [round(float(v), 3) for v in ilc]]
    # (from the face skin only: the mouth's inside and the lips are not fixed, else their dark and red bled in)
    # and the creases' dark paint running on past the cover is lifted to the skin's median there first (it bled
    # in as a grey smudge beside the pucker)
    tfx = (tail_m < 0.02) & (w_lips < 0.3) & (w_int < 0.05) & (d_lips > 0.004)
    tfill = harmonic_fill(clean_ring(vc_, tfx, tail_m > 0.02, edges), tfx, edges, iters=1500)
    tca = sub.attributes.new("wrap_tail_col", "FLOAT_COLOR", "POINT")
    tca.data.foreach_set("color", np.concatenate([tfill, np.ones((len(tfill), 1))], 1).astype(np.float32).ravel())
    tla = sub.attributes.new("wrap_tail", "FLOAT", "POINT")
    tla.data.foreach_set("value", tail_m.astype(np.float32))
    dbg["tail_cover_verts"] = int((tail_m > 0.5).sum())
    # a grinning sculpt's teeth paint (open-mouth rest): on the wrapped head it lies on the closed lips; a copy of the
    # bake has those texels (bright, unsaturated, near the lips) filled in from the lips and skin round them, shown
    # as the keys that close the mouth come on
    TC = p.get("teeth_cover")
    lw_ = None
    teeth_img = None
    lip_paint = None
    WB = p.get("wedge_beard")
    beard_ob = next((o for o in objs if o.type == "CURVES" and o.name.startswith("beard")), None)
    ww_ = None
    if TC:
        teeth_img, dbg["teeth_cover_px"] = teeth_closed(col, sub, d_lips < TC.get("reach", 0.006), TC)
        lc_out = lc_depth = None
        if TC.get("lower_shape"):  # the lower lip's wanted outline on neutral; outside it, chin skin and stubble
            _nk = head.data.shape_keys.key_blocks.get("neutral")
            Pn_ = np.empty(len(Pc) * 3)
            _nk.data.foreach_get("co", Pn_)
            lc_out, lc_depth = lower_crescent(Pc, Pn_.reshape(-1, 3), w_lips, ilm > 0.5, mouth_b["crease_poly"], TC)
            dbg["lower_cut_verts"] = int((lc_out > 0.5).sum())
        if WB:  # the bare wedge under the lower lip takes the chin's stubble paint (and strands, see assemble)
            ww_ = wedge_weight(Pc, edges, w_lips, mouth_b["crease_poly"], beard_ob, WB, w_int)
            if lc_out is not None:
                ww_ = np.maximum(ww_, lc_out)
            dbg["wedge_verts"] = int((ww_ > 0.5).sum())
            dbg["wedge_dbg"] = dict(_WDBG)
            dbg["wedge_stubble_px"] = wedge_stubble(teeth_img, sub, Pc, ww_, WB)
        if TC.get("lip_rgb"):  # ... and the lips repainted in the target's lip colour, a darker seam where they meet
            lw_, lc_ = lip_close_paint(Pc, w_lips, ilm > 0.5, mouth_b["crease_poly"], TC, edges, lc_depth)
            if lc_out is not None:
                lw_ = lw_ * (1 - lc_out)
            la_ = sub.attributes.new("wrap_lipclose", "FLOAT", "POINT")
            la_.data.foreach_set("value", lw_.astype(np.float32))
            lca_ = sub.attributes.new("wrap_lipclose_col", "FLOAT_COLOR", "POINT")
            lca_.data.foreach_set("color", np.concatenate([lc_, np.ones((len(lc_), 1))], 1).astype(np.float32).ravel())
            lip_paint = float(TC.get("lip_rough", 0.55))
    patches_ = [("wrap_nosfix", stc)]
    if p.get("under_eye_fill"):  # 5:4:15t: the skin below each eye, from under the lower lid to under_eye_fill[0]
        # eye radii, takes the colour filled in from the skin around it (fading over under_eye_fill[1] radii): a
        # sculpt's lower-lid paint baked as ghost lines on the wrapped lid
        ro_, fd_ = (float(v) for v in p["under_eye_fill"])
        ue_ = np.zeros(len(Pc))
        free_ = np.zeros(len(Pc), bool)
        for e in eyes_b.values():
            q_ = (Pc - e["c"]) / e["r"]
            de_ = np.linalg.norm(q_, axis=1)
            front_ = Pc[:, 1] < e["c"][1]
            below_ = smoothstep((-q_[:, 2] - 0.2) / 0.25)
            band_ = (1 - smoothstep((de_ - ro_) / fd_)) * smoothstep((de_ - 1.08) / 0.1) * below_ * front_
            ue_ = np.maximum(ue_, band_)
            free_ |= front_ & (de_ < ro_ + fd_)
        ue_ = ue_ * (lidm < 0.5)
        uec_ = harmonic_fill(vc_.copy(), ~free_, edges, iters=1500)
        sub.attributes.new("wrap_undereye", "FLOAT", "POINT").data.foreach_set("value", np.clip(ue_, 0, 1).astype(np.float32))
        sub.attributes.new("wrap_undereye_col", "FLOAT_COLOR", "POINT").data.foreach_set(
            "color", np.concatenate([uec_, np.ones((len(uec_), 1))], 1).astype(np.float32).ravel())
        patches_.append(("wrap_undereye", "wrap_undereye_col"))
        dbg["under_eye_fill"] = int((ue_ > 0.5).sum())
    skin_m = skin_material(col, rough, nrm, lidc, nosc, ilc, patches=patches_, tail="viseme_O" in comps or bool(AK), teeth_img=teeth_img, lip_paint=lip_paint)
    if TC:  # driven by the sum of the closing keys
        fc = skin_m.node_tree.nodes["wrap_teeth_amount"].inputs[1].driver_add("default_value")
        terms = []
        for j_, (kc_, wt_) in enumerate((TC.get("keys") or {}).items()):
            if kc_ not in comps:
                continue
            v4 = fc.driver.variables.new()
            v4.name = f"t{j_}"
            v4.targets[0].id_type = "KEY"
            v4.targets[0].id = head.data.shape_keys
            v4.targets[0].data_path = f'key_blocks["{kc_}"].value'
            terms.append(f"{wt_} * t{j_}")
        fc.driver.expression = " + ".join(terms) or "0"
        if lip_paint is not None and TC.get("lip_keys"):  # the lip repaint by its own weights of the closing keys
            lpn = skin_m.node_tree.nodes["wrap_lip_amount"]
            for lk_ in list(lpn.inputs[1].links):
                skin_m.node_tree.links.remove(lk_)
            fl = lpn.inputs[1].driver_add("default_value")
            tl_ = []
            for j_, (kc_, wt_) in enumerate(TC["lip_keys"].items()):
                if kc_ not in comps:
                    continue
                v5 = fl.driver.variables.new()
                v5.name = f"l{j_}"
                v5.targets[0].id_type = "KEY"
                v5.targets[0].id = head.data.shape_keys
                v5.targets[0].data_path = f'key_blocks["{kc_}"].value'
                tl_.append(f"{wt_} * l{j_}")
            fl.driver.expression = "min(1, " + (" + ".join(tl_) or "0") + ")"
    head.data.materials.append(skin_m)
    if AK:  # the closed lids by side, the tails by the smile, pucker and funnel keys
        BA.lid_side_drivers(skin_m, head, head.data.shape_keys, mid_x, Pc)
        BA.tail_driver(skin_m, head.data.shape_keys, p["neutral_tail_cover"], AK["rest"] == "neutral" and "neutral" in comps)
    for nn_, kn_ in (("wrap_lid_amount", "blink"), ("wrap_lash_amount", "blink"), ("wrap_tail_amount", "viseme_O")):
        if nn_ not in skin_m.node_tree.nodes or AK:
            continue
        fc = skin_m.node_tree.nodes[nn_].inputs[1].driver_add("default_value")
        var = fc.driver.variables.new()
        var.name = "k"
        var.targets[0].id_type = "KEY"
        var.targets[0].id = head.data.shape_keys
        var.targets[0].data_path = f'key_blocks["{kn_}"].value'
        fc.driver.expression = "k"
        if nn_ == "wrap_tail_amount" and "neutral" in comps:  # neutral covers the smile's tails and creases too
            v2 = fc.driver.variables.new()
            v2.name = "n"
            v2.targets[0].id_type = "KEY"
            v2.targets[0].id = head.data.shape_keys
            v2.targets[0].data_path = 'key_blocks["neutral"].value'
            fc.driver.expression = f"k + {p['neutral_tail_cover']} * n"
        if nn_ == "wrap_tail_amount":  # ... and the opened visemes, whose unfolded corners showed the tails' paint
            for j_, kc_ in enumerate(k_ for k_ in p["corner_relax_keys"] if k_ in comps):
                v3 = fc.driver.variables.new()
                v3.name = f"c{j_}"
                v3.targets[0].id_type = "KEY"
                v3.targets[0].id = head.data.shape_keys
                v3.targets[0].data_path = f'key_blocks["{kc_}"].value'
                fc.driver.expression += f" + {p['open_tail_cover']} * c{j_}"
    # mouth interior faces: wet dark-red
    bagm = flat_material("wrap_mouth", (0.07, 0.012, 0.014), 0.35, 0.0)
    backface_mix(bagm, dark=False)
    head.data.materials.append(bagm)
    fi = np.array([min(w_int[list(pl.vertices)]) > 0.5 for pl in sub.polygons])
    sub.polygons.foreach_set("material_index", fi.astype(int))

    # ---- mouth interior parts at MPFB's helper positions, warped
    def wb(pts):
        return tps(pts)

    tu, tl, tg = (wb(M["teeth"][k]) for k in ("upper-teeth", "lower-teeth", "tongue"))
    crease = mouth_b["crease"]
    # a smiling sculpt's corners sit far out: the interior is sized by the face (interocular distance), not the smile
    hw = min(mouth_b["hw"], 0.34 * float(np.linalg.norm(eyes_b["L"]["c"] - eyes_b["R"]["c"])))
    lipfront = Pc[w_lips > 0.5][:, 1].min()

    def box(pts):
        return pts.min(0), pts.max(0)

    mats = {m.name.split(".")[0]: m for o in objs if o.type == "MESH" for m in o.data.materials if m}
    # soft off-white teeth (bright white read as a bar), a wet pink-red tongue, a dark red-brown mouth
    teeth_m = flat_material("wrap_teeth", p["teeth_rgb"], 0.32, 0.08)
    tongue_m = flat_material("wrap_tongue", (0.5, 0.14, 0.13), 0.4, 0.2)
    tbs = tongue_m.node_tree.nodes["Principled BSDF"]
    tbs.inputs["Emission Color"].default_value = (0.5, 0.14, 0.13, 1.0)
    tbs.inputs["Emission Strength"].default_value = p["tongue_glow"]
    cav_m = flat_material("wrap_cavity", (0.035, 0.006, 0.007), 0.5)
    own_ = ("mouth_cavity", "teeth_upper", "teeth_lower", "tongue") + (("gums_upper", "gums_lower") if p.get("own_parts") else ())
    old_parts = [o for o in objs if o.name.split(".")[0] in own_]
    objs = [o for o in objs if o not in old_parts]
    skip_ = set(p.get("own_parts_skip") or ())  # 5:4:15t: of the source's own parts, these are built as without own_parts
    if not p.get("own_parts") or skip_:
        for o in [o for o in old_parts if not p.get("own_parts") or o.name.split(".")[0] in skip_]:
            old_parts.remove(o)
            bpy.data.objects.remove(o, do_unlink=True)
    (u0, u1), (l0, l1), (g0, g1) = box(tu), box(tl), box(tg)
    parts = {}
    if p.get("own_parts"):  # the source's own mouth interior (a sculpt with real cut lips, 5:4:15h): each part is
        # re-framed about its bounding box (local coordinates in [-1, 1], the object's scale its semi-axes, as the
        # wrap's own blobs are), world geometry unchanged, so the jaw, tongue and cavity motion below apply as built
        for o in old_parts:
            W_ = np.array([(o.matrix_world @ v.co)[:] for v in o.data.vertices])
            c_, h_ = (W_.min(0) + W_.max(0)) / 2, np.maximum((W_.max(0) - W_.min(0)) / 2, 1e-5)
            o.parent = None
            o.matrix_world = Matrix.Identity(4)
            o.data.vertices.foreach_set("co", ((W_ - c_) / h_).astype(np.float32).ravel())
            o.data.update()
            o.location, o.scale = c_.tolist(), h_.tolist()
            parts[o.name.split(".")[0]] = o
        bpy.context.view_layer.update()
    # rows of teeth: front just behind the lips, half-widths as the helper arches
    tw = 0.6 * hw  # front teeth: about the mouth's width, the arch's back hidden in the cheeks
    # (separate teeth along a slight arch: one ellipsoid read as a single white bar through an open mouth)
    tr_ = p.get("teeth_row")  # a grinning sculpt's painted teeth give the row's scale: (half width, upper and lower
    # tooth height, arch) in m, so the teeth through A, E and F are the rest grin's (MPFB's helper-sized row read
    # as a narrow picket fence beside it)
    tw_u, hu_t, hl_t, ar_t = (tr_[0], tr_[1], tr_[2], tr_[3]) if tr_ else (tw, 0.0088, 0.0068, 0.006)
    # 5:4:15y: the rows moved forward (dy, toward -y) and up (dz) from their places behind the lips
    tdy_u, tdz_u, tdy_l, tdz_l = (float(v) for v in p["teeth_place"]) if p.get("teeth_place") else (0.0, 0.0, 0.0, 0.0)
    if "teeth_upper" not in parts:
        parts["teeth_upper"] = tooth_row("teeth_upper", tw_u, hu_t, 0.006, ar_t, ((u0[0] + u1[0]) / 2, lipfront + 0.0125 - tdy_u, crease[2] - 0.0005 + tdz_u), teeth_m)
    if "teeth_lower" not in parts:
        parts["teeth_lower"] = tooth_row("teeth_lower", tw_u * 0.9, hl_t, 0.0055, ar_t, ((l0[0] + l1[0]) / 2, lipfront + 0.0205 - tdy_l, crease[2] - 0.011 + tdz_l), teeth_m, lower=True)
    if "tongue" not in parts:  # the tongue fills the floor of the mouth, its front up behind the lower teeth (seen through A and O)
        parts["tongue"] = blob("tongue", (tw * 0.75, 0.014, 0.0048), ((g0[0] + g1[0]) / 2, lipfront + 0.032, crease[2] - 0.0095), tongue_m, None)
    if "mouth_cavity" not in parts:
        parts["mouth_cavity"] = blob("mouth_cavity", (hw * 0.72, 0.015, 0.0105), (crease[0], lipfront + 0.035, crease[2] - 0.002), cav_m, None)
        cav = parts["mouth_cavity"]
        for pl in cav.data.polygons:
            pl.flip()
    dbg["mouth_parts"] = {k: [list(o.location), list(o.scale)] for k, o in parts.items()}
    # jaw parts ride with the lower teeth helper on every key (translation of its warped mean)
    tl_rest_c = tl.mean(0)

    def jaw_delta(mix):
        dv = np.zeros(3)
        for k, v in mix.items():
            if k in M["teeth_keys"]:
                dv += v * (wb(M["teeth"]["lower-teeth"] + M["teeth_keys"][k]).mean(0) - tl_rest_c)
        return dv

    jaw_mix = {k: {k: 1.0} for k in unit_d} | comps
    if AK:  # the ARKit rig: the jaw parts take the lower-teeth helper's rigid motion under each key, the tongue
        # its helper's affine motion (both through the warp's clamped Jacobian, as the skin); the tongue also has
        # the speech driver's tongue controls (5:4:15e) as keys of its own
        jaw_mix = dict(comps)
        Jh = {}
        for gname_ in ("lower-teeth", "tongue"):  # the warp near each helper as a similarity (its clamped Jacobian at the
            # centroid, polar-decomposed): the helper's motion is fitted in MPFB's space and carried over by it, so the
            # jaw keeps MPFB's angle and pivot (fitted after the warp, the helper's anisotropic stretch over-turned it)
            X_ = M["teeth"][gname_]
            c_ = X_.mean(0)
            U_, S_, Vt_ = np.linalg.svd(clamped_jacobian(tps, c_[None], s * p["delta_gain"][0], s * p["delta_gain"][1])[0])
            Jh[gname_] = (X_, c_, wb(c_[None])[0], U_ @ Vt_, float(S_.mean()))

        def helper_fit(gname_, mix, rigid):
            keys_ = M["teeth_keys"] if gname_ == "lower-teeth" else M["tongue_keys"]
            d_ = sum(v * keys_[k] for k, v in mix.items() if k in keys_)
            if not isinstance(d_, np.ndarray) or np.abs(d_).max() < 1e-6:
                return None
            X_, c_, cw_, Q_, sg_ = Jh[gname_]
            A_, t_ = (BA.kabsch if rigid else BA.affine)(X_, X_ + d_)
            A2 = Q_ @ A_ @ Q_.T  # y -> cw + Q A Q^T (y - cw) + sg Q (A c + t - c)
            return A2, cw_ - A2 @ cw_ + sg_ * Q_ @ (A_ @ c_ + t_ - c_)
        # the jaw: a rigid fit of the chin skin's motion under the key's jaw units (so the lower teeth, tongue and
        # the cavity's floor stay with the lower lip and chin as the skin shows them)
        chin_sel = ((Pc[:, 2] < np.polyval(mouth_b["crease_poly"], Pc[:, 0]) - 0.006) & (d_lips > 0.004) & (d_lips < 0.035)
                    & (Pc[:, 1] < lipfront + 0.02) & (w_int < 0.5))

        def jaw_fit(mix):
            d_ = sum(v * unit_d[k] for k, v in mix.items() if k.startswith("fu_jaw") and k in unit_d)
            if not isinstance(d_, np.ndarray):
                return None
            return BA.kabsch(Pc[chin_sel], Pc[chin_sel] + d_[chin_sel])
        dbg["arkit_jaw"] = {"chin_verts": int(chin_sel.sum())}
    for nm_, o in parts.items():
        o.shape_key_add(name="Basis", from_mix=False)
        lco = np.array([v.co[:] for v in o.data.vertices])
        mwo = np.array(o.matrix_world)
        inv = np.array(o.matrix_world.inverted())[:3, :3]
        wx = (lco @ mwo[:3, :3].T)[:, 0]  # x about the part's centre (world)
        wz = None
        if nm_ == "mouth_cavity":
            wz = np.clip(-lco[:, 2], 0, 1)[:, None]  # its lower half drops with the jaw
        if AK and nm_ == "tongue":
            sw_t = float(np.linalg.norm(eyes_b["L"]["c"] - eyes_b["R"]["c"]) / 0.08)
            for k, d_ in BA.tongue_poses(lco, np.array(o.scale), AK["tongue_len"] * sw_t).items():
                kb = o.shape_key_add(name=k, from_mix=False)
                kb.data.foreach_set("co", (lco + d_ @ inv.T).ravel())
                kb.value = 0.0
        for k, mix in jaw_mix.items():
            if AK:
                wpos = lco @ mwo[:3, :3].T + mwo[:3, 3]
                mot = np.zeros_like(wpos)
                if nm_ not in ("teeth_upper", "gums_upper"):
                    fit = jaw_fit(mix)
                    if fit is not None:
                        mot = wpos @ fit[0].T + fit[1] - wpos
                        if nm_ == "teeth_lower":
                            dbg["arkit_jaw"][k] = [round(float(math.degrees(math.acos(np.clip((np.trace(fit[0]) - 1) / 2, -1, 1)))), 1),
                                                   round(1000 * float(np.linalg.norm(mot.mean(0))), 1)]
                    if nm_ == "tongue":  # ... and the tongue its own helper's motion under the key's other units
                        fit = helper_fit("tongue", {k_: v_ for k_, v_ in mix.items() if not k_.startswith("fu_jaw")}, False)
                        if fit is not None:
                            mot = mot + wpos @ fit[0].T + fit[1] - wpos
                if wz is not None:
                    mot = wz * mot
                sx = -0.5 * float(mix.get("kit_mouth_narrow", 0.0))
                off_ = np.array(p["part_offsets"].get(k, {}).get(nm_, (0.0, 0.0, 0.0)))
                loc = mot + np.stack([wx * sx, 0 * wx, 0 * wx], 1) + off_[None]
                if np.abs(loc).max() < 1e-5:
                    continue
                kb = o.shape_key_add(name=k, from_mix=False)
                kb.data.foreach_set("co", (lco + loc @ inv.T).ravel())
                kb.value = 0.0
                continue
            dv = jaw_delta(mix) if nm_ not in ("teeth_upper", "gums_upper") else np.zeros(3)
            # a narrowed mouth (kit_mouth_narrow) narrows the parts behind it too (else the cavity's sides
            # showed through the drawn-in cheeks)
            sx = -0.5 * float(mix.get("kit_mouth_narrow", 0.0))
            off_ = np.array(p["part_offsets"].get(k, {}).get(nm_, (0.0, 0.0, 0.0)))
            if np.linalg.norm(dv) < 3e-4 and not sx and not off_.any():
                continue
            f = {"teeth_upper": 0.0, "teeth_lower": 1.0, "tongue": 0.75, "mouth_cavity": 1.0, "gums_upper": 0.0, "gums_lower": 1.0}[nm_]
            loc = np.outer(np.ones(len(lco)), dv * f) if wz is None else wz * dv[None]
            loc = loc + np.stack([wx * sx, 0 * wx, 0 * wx], 1) + off_[None]
            loc = loc @ inv.T
            kb = o.shape_key_add(name=k, from_mix=False)
            kb.data.foreach_set("co", (lco + loc).ravel())
            kb.value = 0.0

    # ---- assemble: the wrapped head replaces the sculpt; eyes and mouth parts ride on it
    hprops = {k: hd[k] for k in hd.keys() if k in ("chin_z", "head_h")}
    children = [o for o in objs if o.parent == hd]
    for o in children:
        mw = o.matrix_world.copy()
        o.parent = None
        o.matrix_world = mw
    sculpt_name = hd.name
    bpy.data.objects.remove(hd, do_unlink=True)
    head.name = "head"
    head.data.name = "head"
    for k, v in hprops.items():
        head[k] = v
    head["wrap"] = "mpfb_2.0.18"
    for o in list(parts.values()) + children:
        mw = o.matrix_world.copy()
        o.parent = head
        o.matrix_world = mw
    # brows and lashes made as hair curves ride on the face keys (each strand translated with its root's skin)
    ra = sub.attributes.new("wrap_rest", "FLOAT_VECTOR", "POINT")
    ra.data.foreach_set("vector", Pc.astype(np.float32).ravel())
    followed = [o for o in children if o.type == "CURVES"]
    grow_ob = None
    if ww_ is not None and beard_ob is not None:  # beard strands on the wedge, grown in by the closing keys
        grow_ob, dbg["wedge_strands"] = wedge_strands(beard_ob, Pc, sub, ww_, WB)
        if grow_ob is not None:
            followed.append(grow_ob)
    if p.get("beard_off_lips") and beard_ob is not None:  # no beard strand rooted on the wrapped lips (closed, the
        # moustache and chin strands rooted there lay over the lips and hid them)
        # (the lips as painted: lower lip cut back to its crescent is chin, and keeps its strands)
        lipw_eff = lw_ if lw_ is not None else w_lips
        kl_ = KDTree(len(Pc))
        for j_, c_ in enumerate(Pc):
            kl_.insert(c_, j_)
        kl_.balance()
        for bo_ in [beard_ob] + ([grow_ob] if grow_ob is not None else []):
            pts_, off_ = _strand_roots(bo_)
            wl_ = np.array([lipw_eff[kl_.find(c_)[1]] for c_ in pts_[off_[:-1]]])
            bad_ = np.flatnonzero(wl_ > float(p["beard_off_lips"]))
            if len(bad_):
                bo_.data.remove_curves(indices=bad_.tolist())
            dbg.setdefault("beard_off_lips", []).append(int(len(bad_)))
    if p.get("hair_trim"):  # 5:4:15v: the groom's strands hanging onto the bare forehead removed
        tri_h = tris_of(sub)
        dbg["hair_trim"] = {o.name: trim_hair(o, Pc, tri_h, eyes_b, float(p["hair_trim"][0]), float(p["hair_trim"][1]))
                            for o in bpy.data.objects if o.type == "CURVES" and o.name.startswith("hair")}
    for o in followed:
        follow_face(o, head, sub, Pc, eyes_b, lid_edge)
    if grow_ob is not None:
        md_ = grow_ob.modifiers.new("wrap_grow", "NODES")
        md_.node_group = _grow_group()
        fcg = md_.node_group.nodes["grow"].outputs[0].driver_add("default_value")
        tg = []
        for j_, (kc_, wt_) in enumerate((TC.get("keys") or {}).items()):
            if kc_ not in comps:
                continue
            vg_ = fcg.driver.variables.new()
            vg_.name = f"g{j_}"
            vg_.targets[0].id_type = "KEY"
            vg_.targets[0].id = head.data.shape_keys
            vg_.targets[0].data_path = f'key_blocks["{kc_}"].value'
            tg.append(f"{wt_} * g{j_}")
        fcg.driver.expression = " + ".join(tg) or "0"
    dbg["curves_following"] = [o.name for o in followed]
    dbg["bag_faces_removed"] = drop_bag(head, w_lips, w_int, p["bag_keep_rings"])
    if AK:  # the ARKit rig's controls (5:4:15g): the 52 keys, the tongue's controls, eyeballs and mouth parts driven
        # by them, the 5:4:7k names saved as mixes, the relaxed rest
        from ..variants import TONGUE_CONTROLS

        for n_ in TONGUE_CONTROLS:
            head.shape_key_add(name=n_, from_mix=False).value = 0.0
        for kb in list(head.data.shape_keys.key_blocks[1:]):
            if kb.name.startswith("kit_"):
                head.shape_key_remove(kb)
        if BA.fold_key(head, "rest_close"):
            dbg["arkit_rest_close"]["folded"] = True
        if AK["rest"] == "neutral":
            dbg["arkit_rest_folded"] = [o.name for o in [head, *parts.values()] if BA.fold_key(o, "neutral")]
        hk_ = {kb.name for kb in head.data.shape_keys.key_blocks[1:]}
        dbg["arkit_eyes"] = BA.eye_drivers([o for o in children if o.get("charshade") in ("ball", "cornea")], M["eye_turns"], head.data.shape_keys, AK["eye_gain"])
        dbg["arkit_part_drivers"] = BA.part_drivers(list(parts.values()), head.data.shape_keys, hk_)
        BA.save_views(head, AK.get("views"))
        if AK.get("boost"):  # eased responses (5:4:15m): small values of these keys read
            dbg["arkit_ease"] = BA.ease_keys([head, *parts.values()], head.data.shape_keys, AK["boost"])
        dbg["arkit_keys"] = sorted(hk_)
    ss = head.modifiers.new("Subsurf", "SUBSURF")
    ss.levels, ss.render_levels = 1, 1
    if "rest_smile" in head.data.shape_keys.key_blocks:
        head.data.shape_keys.key_blocks["rest_smile"].value = 0.0 if p["source_smiles"] else p["rest_smile"]
    # MPFB's own objects go: nothing of it is saved but the plain wrapped mesh
    for o in (M["h"], M["arm"], ob):
        bpy.data.objects.remove(o, do_unlink=True)
    for idb in list(bpy.data.objects) + list(bpy.data.meshes):
        for kk in [kk for kk in idb.keys() if kk.lower().startswith("mpfb")]:
            del idb[kk]
    bpy.data.orphans_purge(do_local_ids=True, do_linked_ids=True, do_recursive=True)

    # ---- debug image: sculpt front with its landmarks (red) and the warped MPFB landmarks (green)
    lm_w = {k: tps(np.array([lm_m[k]]))[0] for k in names}
    debug_front(dbg_dir / "landmarks.png", co_b, rgb_b, lm_b, Pc, lm_w)

    out.parent.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    try:
        bpy.ops.file.pack_all()
    except RuntimeError:
        pass
    bpy.ops.wm.save_as_mainfile(filepath=str(out), compress=True)
    info = {"blend": str(out), "src": str(src), "sculpt": sculpt_name, "landmarks": names, "head_verts": len(Pc),
            "shape_keys": [kb.name for kb in head.data.shape_keys.key_blocks], "cut_z": float(cut_z),
            "eyes": {k: [v["c"].tolist(), v["r"]] for k, v in eyes_b.items()}, "crease_z": float(crease[2]), **dbg}
    (dbg_dir / "wrap.json").write_text(json.dumps(info, indent=2, default=float))
    return info


# --------------------------------------------------------------------------- expression sheet render


def render_sheet(params: dict) -> dict:
    """Face close-ups of each expression on the look-dev stage (same lights, cyclorama and view transform)."""
    from ..blender import lookdev as LD
    from ..cache import gpu_lock

    P = LD.P
    P.reset()
    objs = LD._load(Path(params["blend"]))
    LD._normalise(objs, params["height"], 0.0)
    LD._stage(params["height"])
    sc = bpy.context.scene
    rs = sc.render
    rs.engine = "CYCLES"
    sc.cycles.device = "GPU"
    prefs = bpy.context.preferences.addons["cycles"].preferences
    try:
        prefs.compute_device_type = "METAL"
        prefs.get_devices()
        for dv in prefs.devices:
            dv.use = True
    except Exception:
        sc.cycles.device = "CPU"
    if params.get("cpu"):
        sc.cycles.device = "CPU"
    sc.cycles.samples = params.get("samples", 48)
    sc.cycles.use_denoising = True
    sc.view_settings.view_transform = "Khronos PBR Neutral"
    sc.view_settings.look = "None"
    rs.image_settings.file_format = "PNG"
    balls = [o for o in objs if o.get("charshade") == "ball"]
    bpy.context.view_layer.update()
    eye_mid = sum((o.matrix_world.translation for o in balls), Vector()) / len(balls)
    iod = (balls[0].matrix_world.translation - balls[1].matrix_world.translation).length
    tgt = eye_mid + Vector((0, 0, -0.55 * iod))
    yaw = math.radians(params.get("yaw", 12))
    dist = 0.62 * iod / 0.08
    if params.get("camera", "close") == "portrait":  # the look-dev portrait's camera (85 mm from 1.75 m, 12 degrees
        # off axis, 2 cm above its target), so the face keeps the portrait's perspective: the frame is the same
        # close-up crop of that view (rendered as a border crop of a larger frame), not a camera 0.5 m away
        pd = 1.75
        cam = LD._camera("face", tgt + Vector((math.sin(yaw) * pd, -math.cos(yaw) * pd, 0.02)), tgt, 85)
        k_ = pd / dist
        rs.resolution_x, rs.resolution_y = round(720 * k_), round(800 * k_)
        rs.use_border, rs.use_crop_to_border = True, True
        rs.border_min_x, rs.border_max_x = 0.5 - 0.5 / k_, 0.5 + 0.5 / k_
        rs.border_min_y, rs.border_max_y = 0.5 - 0.5 / k_, 0.5 + 0.5 / k_
    else:  # 85 mm from about 0.5 m (the sheets up to ada_wrap8 and bram_wrap4)
        cam = LD._camera("face", tgt + Vector((math.sin(yaw) * dist, -math.cos(yaw) * dist, 0.01)), tgt, 85)
        rs.resolution_x, rs.resolution_y = 720, 800
    cam.data.dof.use_dof = False
    sc.camera = cam
    out_dir = Path(params["out_dir"])
    out_dir.mkdir(parents=True, exist_ok=True)
    keyed = [o for o in objs if o.type == "MESH" and o.data.shape_keys]
    # an ARKit rig (5:4:15g) keeps the 5:4:7k names as mixes of its keys (`face_views`): a label naming one is expanded
    views = next((json.loads(o["face_views"]) for o in objs if "face_views" in o.keys()), {})
    res = {}
    for label, vals in {**(params.get("table") or SHEET), **params.get("mixes", {})}.items():
        if params.get("only") and label not in params["only"] and label not in params.get("mixes", {}):
            continue
        ex: dict = {}
        for k, v in vals.items():
            for kk, vv in (views[k].items() if k in views else [(k, 1.0)]):
                ex[kk] = ex.get(kk, 0.0) + v * vv
        vals = ex
        if any(not any(k in o.data.shape_keys.key_blocks for o in keyed) for k in vals):
            continue
        for o in keyed:
            for kb in o.data.shape_keys.key_blocks[1:]:
                v = vals.get(kb.name, 0.0)
                kb.slider_min = min(kb.slider_min, v)
                kb.slider_max = max(kb.slider_max, v)
                kb.value = v
        rs.filepath = str(out_dir / f"{label}.png")
        with gpu_lock():
            bpy.ops.render.render(write_still=True)
        res[label] = rs.filepath
    return res


if __name__ == "__main__":
    mode, pf = sys.argv[-2], sys.argv[-1]
    prm = json.loads(Path(pf).read_text())
    if mode == "build":
        print("WRAP " + json.dumps(build(prm), default=float))
    else:
        print("SHEET " + json.dumps(render_sheet(prm)))
