"""Rig and face-shape transfer feasibility: MPFB as an invisible donor for the part-based Ada.

Implements 5:4:7h. Runs in its own bpy process (MPFB loads only here):
`uv run python -m dma_studio.sprint.rigtest [--src <B .blend>] [--version N] [--render] [--samples 48]`.

Donor: the stylised MPFB human of 5:4:7g (game-engine rig, face-unit shape keys).
Receiver: agent B's assembled Ada (B_parts3: generated head with a cut lip seam and mouth interior, kit eyes).
  1. scale the donor to the receiver's height; its skeleton replaces the receiver's rig;
     body and head get deform weights from the nearest donor vertex
  2. align the donor head to the generated head by landmarks (nose tip, crown, mouth, width at the nose)
  3. carry every donor face-unit shape key to the generated head: per receiver vertex, the
     barycentric delta of the nearest donor triangle (lips above/below B's seam only to their own lip),
     faded out beyond a few millimetres, smoothed
  4. kit keys: blink closes the kit lids over the real eyeballs, brow geometry over the painted brows
     lifts with brows-up, M presses the lips; the lower teeth ride with the lower lip
  5. save one self-contained .blend per test pose (ada_expr<N>_<pose>) and render them
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

STUDIO = Path(__file__).resolve().parents[3]
OUT_DIR = STUDIO / ".cache" / "candidates" / "ada_rigtest"
DEFAULT_SRC = STUDIO / ".cache" / "candidates" / "ada_B" / "B_parts3.blend"


def stem(version: int) -> str:
    """Blend and render name prefix of a round: ada_expr (round 1), ada_expr2, ..."""
    return "ada_expr" if version == 1 else f"ada_expr{version}"

# Test expressions: visemes A, E, O, M, F plus blink, smile and brows-up. MPFB's bundled face units (its viseme
# packs are not bundled) drive the skin; kit_* keys drive what the donor cannot reach on this head: the kit lids,
# the brow geometry and pressed lips. Nothing drives the tongue: it stays at rest.
POSES = {
    "rest": {},
    "A": {"expr_mouth-open": 0.75, "expr_mouth-retraction": 0.15},
    "E": {"expr_mouth-open": 0.3, "expr_mouth-retraction": 0.7, "expr_mouth-upward-retraction": 0.25},
    "O": {"expr_mouth-open": 0.5, "expr_mouth-pursing": 0.75, "expr_mouth-protusion": 0.3},
    "M": {"kit_lips_press": 1.0},
    "F": {"expr_mouth-depression-retraction": 0.5, "expr_mouth-open": 0.12, "expr_mouth-upward-retraction": 0.5},
    "blink": {"kit_blink_L": 1.0, "kit_blink_R": 1.0},
    "smile": {"expr_mouth-corner-puller": 1.0, "expr_mouth-elevation": 0.25, "expr_eye-left-slit": 0.3, "expr_eye-right-slit": 0.3},
    "brows_up": {"expr_eyebrows-left-up": 1.0, "expr_eyebrows-right-up": 1.0, "expr_eyebrows-left-inner-up": 0.5, "expr_eyebrows-right-inner-up": 0.5, "kit_brows_up": 1.0},
}


def _keys(ob):
    import numpy as np

    out = {}
    for kb in ob.data.shape_keys.key_blocks:
        a = np.empty(len(kb.data) * 3)
        kb.data.foreach_get("co", a)
        out[kb.name] = a.reshape(-1, 3)
    return out


def _world(ob):
    import numpy as np

    n = len(ob.data.vertices)
    co = np.empty(n * 3)
    ob.data.vertices.foreach_get("co", co)
    m = np.array(ob.matrix_world)
    return co.reshape(n, 3) @ m[:3, :3].T + m[:3, 3]


def _landmarks(co):
    """Nose tip (most forward point near the midline in the face band), crown, width at the nose."""
    import numpy as np

    top = co[:, 2].max()
    band = (np.abs(co[:, 0]) < 0.006) & (co[:, 2] < top - 0.08) & (co[:, 2] > top - 0.2)
    nose = co[band][co[band][:, 1].argmin()]
    lvl = np.abs(co[:, 2] - nose[2]) < 0.01
    width = co[lvl][:, 0].max() - co[lvl][:, 0].min()
    return nose, top, width


def _vertex_rgb(ob):
    """Per-vertex colour of a generated head, sampled from its baked texture (linear, 0-1)."""
    import numpy as np

    img = next(n.image for m in ob.data.materials if m and m.node_tree for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image)
    w, hgt = img.size
    px = np.empty(w * hgt * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(hgt, w, 4)
    me = ob.data
    uv = np.empty(len(me.loops) * 2)
    me.uv_layers.active.data.foreach_get("uv", uv)
    vi = np.empty(len(me.loops), int)
    me.loops.foreach_get("vertex_index", vi)
    vuv = np.zeros((len(me.vertices), 2))
    vuv[vi] = uv.reshape(-1, 2)
    xs = np.clip((vuv[:, 0] % 1) * (w - 1), 0, w - 1).astype(int)
    ys = np.clip((vuv[:, 1] % 1) * (hgt - 1), 0, hgt - 1).astype(int)
    return px[ys, xs, :3]


def _lips(ob, co, nose):
    """Lip vertices of a generated head, found by colour in its baked texture below the nose."""
    import numpy as np

    rgb = _vertex_rgb(ob)
    r, g = rgb[:, 0], rgb[:, 1]
    region = (co[:, 2] < nose[2] - 0.004) & (co[:, 2] > nose[2] - 0.07) & (np.abs(co[:, 0]) < 0.035) & (co[:, 1] < nose[1] + 0.035)
    redness = (r - g) / (r + 1e-4)
    skin = np.median(redness[region])
    lips = region & (redness > skin + 0.6 * (np.percentile(redness[region], 98) - skin))
    return lips


def _warp(pts, d, r):
    """Piecewise-linear landmark warp of donor points: z through chin/mouth/nose/crown, x by level."""
    import numpy as np

    zs_d = [d["mouth"][2] - 0.6 * (d["nose"][2] - d["mouth"][2]) * 3, d["mouth"][2], d["nose"][2], d["top"]]
    zs_r = [r["mouth"][2] - 0.6 * (r["nose"][2] - r["mouth"][2]) * 3, r["mouth"][2], r["nose"][2], r["top"]]
    out = pts.copy()
    out[:, 2] = np.interp(pts[:, 2], zs_d, zs_r, left=None, right=None)
    lo = pts[:, 2] < zs_d[0]
    out[lo, 2] = zs_r[0] + (pts[lo, 2] - zs_d[0]) * (zs_r[1] - zs_r[0]) / (zs_d[1] - zs_d[0])
    sx = np.interp(pts[:, 2], [d["mouth"][2], d["nose"][2] + 0.03], [r["mouth_w"] / d["mouth_w"], r["width"] / d["width"]])
    out[:, 0] = r["nose"][0] + (pts[:, 0] - d["nose"][0]) * sx
    sy = (r["width"] / d["width"] + (r["top"] - r["nose"][2]) / (d["top"] - d["nose"][2])) / 2
    out[:, 1] = r["nose"][1] + (pts[:, 1] - d["nose"][1]) * sy
    return out, np.array([np.median(sx), sy, (zs_r[2] - zs_r[1]) / (zs_d[2] - zs_d[1])])


def _smoothstep(x):
    import numpy as np

    x = np.clip(x, 0.0, 1.0)
    return x * x * (3 - 2 * x)


def _cornea_r(d, r, iris_frac=0.6):
    """Radius of the kit cornea (charshade._eyeball) along the directions `d` from the eye centre, eye looking -y."""
    import numpy as np

    u = d / (np.linalg.norm(d, axis=1)[:, None] + 1e-12)
    s = np.hypot(u[:, 0], u[:, 2])
    k = np.clip(1 - (s / (iris_frac * 1.08)) ** 2, 0, 1) * (u[:, 1] < 0)
    return r * (1 + 0.09 * k * k)


def _lid_lines(co, c, r):
    """The kit eye opening around one real eyeball: charshade pulls the painted opening inside the ball, so the
    vertices within it give the upper and lower lid lines as elevation (about the eye centre) per azimuth.
    Returns (azimuth range, top(ph), bottom(ph)) with smooth quadratic lines that meet past the corners."""
    import numpy as np

    d = co - c
    L = np.linalg.norm(d, axis=1)
    th = np.arcsin(np.clip(d[:, 2] / np.maximum(L, 1e-9), -1, 1))
    ph = np.arctan2(d[:, 0], -d[:, 1])
    inside = (-d[:, 1] > 0.15 * r) & (L < 0.995 * r)
    p0, p1 = np.percentile(ph[inside], [1, 99])
    cent, tops, bots = [], [], []
    for b0, b1 in zip(np.linspace(p0, p1, 21)[:-1], np.linspace(p0, p1, 21)[1:]):
        m = inside & (ph >= b0) & (ph < b1)
        if m.sum() >= 4:
            cent.append((b0 + b1) / 2)
            tops.append(np.percentile(th[m], 98))
            bots.append(np.percentile(th[m], 2))
    ft, fb = np.polyfit(cent, tops, 2), np.polyfit(cent, bots, 2)
    lo, hi = cent[0] - 0.12, cent[-1] + 0.12

    def lines(phi):
        phi = np.clip(phi, lo, hi)
        t, b = np.polyval(ft, phi), np.polyval(fb, phi)
        fade = _smoothstep((np.minimum(phi - lo, hi - phi)) / 0.2)
        m = (t + b) / 2
        return m + (t - m) * fade, m + (b - m) * fade

    return (lo, hi), lines


LID_OPEN = 2.1  # radians the lid shells are rolled up (into the head, behind the brow) when the eye is open


def _lid_shell(name, c, r, rng_ph, lines, skin_rgb):
    """A kit lid for one real eyeball: a skin shell over the cornea from just above the lower lid line up under the
    upper lid, with a lash line at its edge, built closed and then rolled up by LID_OPEN about the eye's
    horizontal axis, where it sits hidden inside the head. Its lid bone rolls it down to blink."""
    import bpy
    import numpy as np

    lo, hi = rng_ph
    nu, nv = 40, 22
    verts, faces, mats = [], [], []
    phs = np.linspace(lo - 0.08, hi + 0.08, nu + 1)
    top, bot = lines(phs)
    edge = bot + 0.18 * (top - bot)  # where the closed lids meet: low, as in a real blink
    side = _smoothstep((np.minimum(phs - lo + 0.08, hi + 0.08 - phs)) / 0.3)
    for j in range(nv + 1):
        t = j / nv
        for i, phv in enumerate(phs):
            thv = edge[i] + t * (top[i] + 0.55 - edge[i])
            # proud of the cornea over the opening; tucks under the skin at the corners and toward the crease
            rad = r * (1.0 + 0.11 * side[i] * (1 - _smoothstep((t - 0.55) / 0.45)))
            verts.append(c + rad * np.array([np.sin(phv) * np.cos(thv), -np.cos(phv) * np.cos(thv), np.sin(thv)]))
    for j in range(nv):
        for i in range(nu):
            a0 = j * (nu + 1) + i
            faces.append((a0, a0 + 1, a0 + nu + 2, a0 + nu + 1))
            mats.append(1 if j == 0 else 0)  # the first row is the lash line
    verts = np.array(verts)
    ca, sa = np.cos(-LID_OPEN), np.sin(-LID_OPEN)  # roll up (rotation about +x by -LID_OPEN)
    d = verts - c
    verts = c + np.stack([d[:, 0], d[:, 1] * ca - d[:, 2] * sa, d[:, 1] * sa + d[:, 2] * ca], 1)
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(v) for v in verts], [], faces)
    me.polygons.foreach_set("material_index", mats)
    for pl in me.polygons:
        pl.use_smooth = True
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    skin = bpy.data.materials.get("kit_lid") or bpy.data.materials.new("kit_lid")
    skin.use_nodes = True
    bs = skin.node_tree.nodes["Principled BSDF"]
    lin = skin_rgb  # Image.pixels of the baked texture read back linear already
    bs.inputs["Base Color"].default_value = (*lin.tolist(), 1)
    bs.inputs["Subsurface Weight"].default_value = 0.22  # as B's head skin (blender_parts.skin)
    bs.inputs["Subsurface Radius"].default_value = (1.0, 0.45, 0.25)
    bs.inputs["Subsurface Scale"].default_value = 0.012
    bs.inputs["Roughness"].default_value = 0.5
    bs.inputs["Specular IOR Level"].default_value = 0.4
    lash = bpy.data.materials.get("kit_lash") or bpy.data.materials.new("kit_lash")
    lash.use_nodes = True
    lash.node_tree.nodes["Principled BSDF"].inputs["Base Color"].default_value = (0.035, 0.02, 0.015, 1)
    lash.node_tree.nodes["Principled BSDF"].inputs["Roughness"].default_value = 0.6
    me.materials.append(skin)
    me.materials.append(lash)
    return ob


def _eye_specs():
    """(centre, radius) of each kit eyeball, from its object transform."""
    import bpy
    import numpy as np

    out = []
    for o in bpy.data.objects:
        if o.get("charshade") == "ball" or (o.type == "MESH" and o.name.endswith("_ball")):
            m = np.array(o.matrix_world)
            out.append((m[:3, 3].copy(), float(np.linalg.norm(m[:3, 0]))))
    return out


def _brows(rh, co, eyes):
    """Painted brows of the generated head, found as darker texture over each eye. Returns the mask and its colour."""
    import numpy as np

    rgb = _vertex_rgb(rh)
    lum = rgb.mean(1)
    mask = np.zeros(len(co), bool)
    for c, r in eyes:
        reg = (co[:, 2] > c[2] + 0.8 * r) & (co[:, 2] < c[2] + 3.2 * r) & (np.abs(co[:, 0] - c[0]) < 2.4 * r) & (co[:, 1] < c[1] - 0.3 * r)
        mask |= reg & (co[:, 2] > c[2] + 1.2 * r) & (lum < 0.85 * np.median(lum[reg]))
    return mask, np.median(rgb[mask], 0)


def _brow_strands(rh, co, nrm, mask, eyes, color, rng):
    """Brow geometry over the painted brows: tapered hair ribbons rooted on the brow, combed along it toward the
    temple. Returns the object and, per mesh vertex, the head vertex it is rooted at."""
    import bpy
    import numpy as np

    verts, faces, root = [], [], []
    for c, r in eyes:
        side = np.flatnonzero(mask & (np.sign(co[:, 0] - 0.0) == np.sign(c[0])))
        if len(side) < 10:
            continue
        x, z = co[side, 0], co[side, 2]
        k = np.polyfit(x, z, 2)
        out_s = np.sign(c[0])
        x_in, x_out = (x.min(), x.max()) if out_s > 0 else (x.max(), x.min())
        for i in rng.choice(side, size=min(450, len(side)), replace=False):
            p, n = co[i], nrm[i]
            slope = 2 * k[0] * p[0] + k[1]
            t = np.array([out_s, 0.0, slope * out_s])
            frac = (p[0] - x_in) / (x_out - x_in + 1e-9)
            t[2] += max(0.0, 0.6 - frac) * 1.4  # the inner end grows upward
            t += rng.normal(0, 0.12, 3)
            t -= n * (t @ n)
            t /= np.linalg.norm(t) + 1e-12
            b = np.cross(n, t)
            ln = rng.uniform(0.0035, 0.0058)
            base = len(verts)
            for j, (s_, lift, wid) in enumerate(((0.0, 0.0004, 0.00055), (0.5, 0.0006, 0.0004), (1.0, 0.00045, 0.00008))):
                q = p + t * ln * s_ + n * lift
                verts += [q - b * wid, q + b * wid]
                root += [i, i]
            for j in range(2):
                a0 = base + 2 * j
                faces.append((a0, a0 + 1, a0 + 3, a0 + 2))
    me = bpy.data.meshes.new("brows")
    me.from_pydata([tuple(v) for v in verts], [], faces)
    for pl in me.polygons:
        pl.use_smooth = True
    ob = bpy.data.objects.new("brows", me)
    bpy.context.scene.collection.objects.link(ob)
    mat = bpy.data.materials.new("brows")
    mat.use_nodes = True
    bs = mat.node_tree.nodes["Principled BSDF"]
    lin = np.where(color <= 0.04045, color / 12.92, ((color + 0.055) / 1.055) ** 2.4) * 0.3
    bs.inputs["Base Color"].default_value = (*lin.tolist(), 1)
    bs.inputs["Roughness"].default_value = 0.65
    me.materials.append(mat)
    return ob, np.array(root)


def _region_falloff(co, seed, sigma, edges, iters=6):
    """Smooth 0-1 weight around the `seed` vertices: gaussian in distance to the nearest seed, then smoothed."""
    import numpy as np
    from mathutils.kdtree import KDTree

    from .blender_built import laplacian

    pts = co[seed]
    kd = KDTree(len(pts))
    for i, q in enumerate(pts):
        kd.insert(q, i)
    kd.balance()
    lo, hi = pts.min(0) - 3 * sigma, pts.max(0) + 3 * sigma
    cand = np.flatnonzero(((co >= lo) & (co <= hi)).all(1))
    w = np.zeros(len(co))
    for i in cand:
        w[i] = np.exp(-(kd.find(co[i])[2] ** 2) / (2 * sigma * sigma))
    return laplacian(w[:, None], edges, np.ones(len(co)), iters)[:, 0]


def _copy_weights(dst, names, W, src_idx):
    """W: donor (n_src, n_groups) weights; quantised so vertex_groups.add runs per weight level."""
    import numpy as np

    Wd = W[src_idx]
    for j, nm in enumerate(names):
        col = Wd[:, j]
        nz = np.flatnonzero(col > 0.004)
        if not len(nz):
            continue
        vg = dst.vertex_groups.get(nm) or dst.vertex_groups.new(name=nm)
        q = np.round(col[nz] * 50) / 50
        for lv in np.unique(q):
            if lv <= 0:
                continue
            vg.add(nz[q == lv].tolist(), float(lv), "REPLACE")


def build(src: Path, version: int = 2) -> dict:
    import bpy
    import numpy as np
    from mathutils import Vector
    from mathutils.bvhtree import BVHTree
    from mathutils.kdtree import KDTree

    from . import blender_built as BB

    # ---- donor
    HS, TS, LS = BB.load_mpfb()
    p = dict(BB.DEFAULTS)
    h, arm, g0, _ = BB.build_body(HS, TS, LS, p)
    BB.strip_helpers(h, g0)
    K = _keys(h)
    rest = K["dma_stylise"]  # stylised rest shape (absolute)
    basis = K["Basis"]
    deltas = {k: v - basis for k, v in K.items() if k.startswith("expr_")}
    names = [vg.name for vg in h.vertex_groups]
    g_lips = BB.group_index(h)["lips"]
    W = np.zeros((len(rest), len(names)))
    for v in h.data.vertices:
        for g in v.groups:
            W[v.index, g.group] = g.weight
    polys = [tuple(pl.vertices) for pl in h.data.polygons]
    tris = []
    for pl in polys:
        for i in range(1, len(pl) - 1):
            tris.append((pl[0], pl[i], pl[i + 1]))
    tris = np.array(tris)
    bones_rest = {b.name: (np.array(b.head_local), np.array(b.tail_local)) for b in arm.data.bones}
    arm_data = arm.data
    arm_data.name = "donor_rig"

    # ---- receiver (B's assembled Ada) appended into the same file
    with bpy.data.libraries.load(str(src), link=False) as (df, dt):
        dt.objects = list(df.objects)
    for o in dt.objects:
        bpy.context.scene.collection.objects.link(o)
    bpy.context.view_layer.update()
    meshes = [o for o in dt.objects if o.type == "MESH"]
    rb = next(o for o in meshes if o.name.startswith("body"))
    rh = next(o for o in meshes if o.name.startswith("head"))
    rigid = [o for o in dt.objects if o.type in ("CURVES", "MESH") and o not in (rb, rh)]  # hair, kit eyes
    hb_co = _world(rb)

    # 1. donor scaled to the receiver's height
    top_r = max(hb_co[:, 2].max(), _world(rh)[:, 2].max())
    s = top_r / rest[:, 2].max()
    donor_world = rest * s
    arm.scale = (s, s, s)
    bpy.context.view_layer.update()
    for o in [rb, rh, *rigid]:
        mw = o.matrix_world.copy()
        o.parent = None
        o.matrix_world = mw
    for o in [rb, rh]:
        for vg in list(o.vertex_groups):
            o.vertex_groups.remove(vg)
        for m in [m for m in o.modifiers if m.type == "ARMATURE"]:
            o.modifiers.remove(m)
    for o in [o for o in dt.objects if o.type == "ARMATURE"]:
        bpy.data.objects.remove(o, do_unlink=True)
    bpy.data.objects.remove(h, do_unlink=True)  # donor mesh goes; only its data was needed

    kd = KDTree(len(donor_world))
    for i, c in enumerate(donor_world):
        kd.insert(c, i)
    kd.balance()
    _copy_weights(rb, names, W, np.array([kd.find(c)[1] for c in hb_co]))

    # 2. B's lip seam (5:4:7d). B cuts it before the kit's weld (charshade.weld merges by distance), which
    #    closes it again, so it is re-cut here at B's seam height, read off B's teeth (centred on the seam)
    hh_co = _world(rh)
    tu = next((o for o in rigid if o.name.startswith("teeth_upper")), None)
    tlo = next((o for o in rigid if o.name.startswith("teeth_lower")), None)
    if tu is None or tlo is None:
        raise RuntimeError(f"{src.name}: no mouth interior (needs B_parts3 or later, 5:4:7d)")
    seam_z = float((tu.matrix_world.translation.z + tlo.matrix_world.translation.z) / 2)
    cx = float(tu.matrix_world.translation.x)
    half_w = float(tu.matrix_world.to_scale().x) / 0.55  # B: upper teeth are 0.55 of the seam half-width
    near = (np.abs(hh_co[:, 0] - cx) < 0.005) & (np.abs(hh_co[:, 2] - seam_z) < 0.004)
    front_y = float(hh_co[near, 1].min())
    # B's seam height is read off the 2D concept and lands on the lower lip's front; the cut follows the crease
    # where the lips meet instead: per x, the most recessed point of the front lip profile, fitted by a quadratic
    xs_, zs_ = [], []
    for xb in np.linspace(cx - 0.85 * half_w, cx + 0.85 * half_w, 15):
        m = (np.abs(hh_co[:, 0] - xb) < 0.001) & (hh_co[:, 2] > seam_z - 0.004) & (hh_co[:, 2] < seam_z + 0.012) & (hh_co[:, 1] < front_y + 0.012)
        if m.sum() < 8:
            continue
        zb = np.arange(seam_z - 0.004, seam_z + 0.012, 0.0005)
        prof = [(z0 + 0.00025, hh_co[m & (np.abs(hh_co[:, 2] - z0 - 0.00025) < 0.00025), 1].min()) for z0 in zb if (m & (np.abs(hh_co[:, 2] - z0 - 0.00025) < 0.00025)).any()]
        prof = np.array(prof)
        k = int(np.argmax(prof[:, 1]))
        if 0 < k < len(prof) - 1:  # a real crease, not the window's edge
            xs_.append(xb)
            zs_.append(prof[k, 0])
    crease = np.polyfit(xs_, zs_, 2) if len(xs_) >= 5 else np.array([0.0, 0.0, seam_z])
    seam_b = seam_z
    seam_z = float(np.polyval(crease, cx))
    import bmesh as _bm

    mw_h = rh.matrix_world
    mw_np = np.array(mw_h)
    me = rh.data
    lco = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", lco)
    lco = lco.reshape(-1, 3)
    # flatten the crease to z = seam_z (world z is local z up to scale/offset), cut with a plane, restore
    up_l = np.linalg.inv(mw_np[:3, :3]) @ np.array([0.0, 0.0, 1.0])  # world +z in head-local units
    shift = np.polyval(crease, hh_co[:, 0]) - seam_z
    me.vertices.foreach_set("co", (lco - np.outer(shift, up_l)).ravel())
    bm = _bm.new()
    bm.from_mesh(me)
    faces = [f for f in bm.faces if (lambda c: abs(c.x - cx) < half_w + 0.004 and abs(c.z - seam_z) < 0.006 and c.y < front_y + 0.012)(mw_h @ f.calc_center_median())]
    geom = list({v for f in faces for v in f.verts}) + list({e for f in faces for e in f.edges}) + faces
    res = _bm.ops.bisect_plane(bm, geom=geom, plane_co=mw_h.inverted() @ Vector((0, 0, seam_z)), plane_no=Vector((0, 0, 1)))
    cut = [e for e in res["geom_cut"] if isinstance(e, _bm.types.BMEdge) and all(abs((mw_h @ v.co).x - cx) < half_w * 0.98 for v in e.verts)]
    n_cut = len(cut)
    _bm.ops.split_edges(bm, edges=cut)
    bm.to_mesh(me)
    bm.free()
    lco = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", lco)
    lco = lco.reshape(-1, 3)
    wx = lco @ mw_np[0, :3] + mw_np[0, 3]
    me.vertices.foreach_set("co", (lco + np.outer(np.polyval(crease, wx) - seam_z, up_l)).ravel())
    me.update()
    hh_co = _world(rh)

    # 2b. donor head aligned to the generated head by landmarks: crown, nose tip, width, and the mouth line
    #     (receiver: B's seam; donor: between the lip vertices its mouth-open key leaves and those it drops)
    head_z0 = bones_rest["neck_01"][0][2] * s
    dh = donor_world[:, 2] > head_z0
    n_d, top_d, w_d = _landmarks(donor_world[dh])
    n_r, top_r2, w_r = _landmarks(hh_co)
    lip_r = _lips(rh, hh_co, n_r)
    lc = donor_world[g_lips]
    drop = -deltas["expr_mouth-open"][g_lips, 2]
    lo_lip = drop > 0.5 * drop.max()
    line_d = (lc[~lo_lip, 2].min() + lc[lo_lip, 2].max()) / 2
    md = {"nose": n_d, "top": top_d, "width": w_d, "mouth": np.array([0.0, lc[:, 1].min(), line_d]), "mouth_w": lc[:, 0].max() - lc[:, 0].min()}
    mr = {"nose": n_r, "top": top_r2, "width": w_r, "mouth": np.array([cx, front_y, seam_z]), "mouth_w": 2 * half_w}
    aligned, S = _warp(donor_world, md, mr)
    landmarks = {"donor": {k: (v.tolist() if hasattr(v, "tolist") else v) for k, v in md.items()},
                 "receiver": {k: (v.tolist() if hasattr(v, "tolist") else v) for k, v in mr.items()}, "lip_verts": int(lip_r.sum())}

    def line(x):
        return np.polyval(crease, np.asarray(x, float))

    # side of each mouth vertex: by the centroid of its faces
    acc = np.zeros(len(hh_co))
    cnt = np.zeros(len(hh_co))
    for pl in rh.data.polygons:
        vs = list(pl.vertices)
        cc = hh_co[vs].mean(0)
        d = cc[2] - line(cc[0])
        acc[vs] += d
        cnt[vs] += 1
    side = np.sign(acc / np.maximum(cnt, 1))
    in_mouth = (np.abs(hh_co[:, 0] - cx) < half_w + 0.012) & (np.abs(hh_co[:, 2] - line(hh_co[:, 0])) < 0.007) & (hh_co[:, 1] < front_y + 0.02)

    kd2 = KDTree(len(aligned))
    for i, c in enumerate(aligned):
        kd2.insert(c, i)
    kd2.balance()
    _copy_weights(rh, names, W, np.array([kd2.find(c)[1] for c in hh_co]))

    # 3. face-unit shape keys: nearest donor triangle (outer surface; mouth vertices only to their own
    #    lip), barycentric delta, distance falloff
    mz = seam_z
    cav = (np.abs(aligned[:, 0] - cx) < half_w + 0.012) & (np.abs(aligned[:, 2] - mz) < 0.02) & (aligned[:, 1] > front_y + 0.008)
    tv = aligned[tris]
    tn = np.cross(tv[:, 1] - tv[:, 0], tv[:, 2] - tv[:, 0])
    tn /= np.linalg.norm(tn, axis=1)[:, None] + 1e-12
    near_mouth = (np.abs(tv[:, :, 0].mean(1) - cx) < half_w + 0.015) & (np.abs(tv[:, :, 2].mean(1) - mz) < 0.025)
    ok = ~cav[tris].any(1) & ~(near_mouth & (tn[:, 1] > -0.25))  # mouth: only forward-facing lip skin
    # upper / lower lip of the donor by what its mouth-open key does (the upper lip's middle hangs below any
    # straight line): the jaw side drops, the upper side stays
    dz_open = -deltas["expr_mouth-open"][:, 2]
    jaw_d = (dz_open > 0.35 * dz_open.max())[tris]
    sets = {"all": ok, "up": ok & ~jaw_d.any(1), "lo": ok & jaw_d.all(1)}
    trees = {k: (np.flatnonzero(m), BVHTree.FromPolygons([Vector(c) for c in aligned], tris[m].tolist())) for k, m in sets.items()}
    face_idx = np.empty(len(hh_co), int)
    bary = np.empty((len(hh_co), 3))
    dist = np.empty(len(hh_co))
    for i, c in enumerate(hh_co):
        key = ("up" if side[i] > 0 else "lo") if in_mouth[i] else "all"
        idx, tree = trees[key]
        loc, _, fi, d = tree.find_nearest(Vector(c))
        fi = idx[fi]
        face_idx[i], dist[i] = fi, d
        a_, b_, c_ = aligned[tris[fi]]
        v0, v1, v2 = b_ - a_, c_ - a_, np.array(loc) - a_
        d00, d01, d11 = v0 @ v0, v0 @ v1, v1 @ v1
        d20, d21 = v2 @ v0, v2 @ v1
        den = d00 * d11 - d01 * d01 or 1e-12
        wv = (d11 * d20 - d01 * d21) / den
        ww = (d00 * d21 - d01 * d20) / den
        bary[i] = (1 - wv - ww, wv, ww)
    fall = np.clip(1.0 - (dist - 0.02) / 0.02, 0.0, 1.0)  # wide: the jaw must carry the chin with the lower lip
    mw_inv = np.array(rh.matrix_world.inverted())[:3, :3]
    from .blender_built import edges_of, laplacian

    edges_h = edges_of(rh.data)  # after the mouth split: smoothing never crosses the lips
    if not rh.data.shape_keys:
        rh.shape_key_add(name="Basis", from_mix=False)
    base_local = _keys(rh)["Basis"]

    def add_key(name, dv):
        kb = rh.shape_key_add(name=name, from_mix=False)
        kb.data.foreach_set("co", (base_local + dv @ mw_inv.T).ravel())
        kb.value = 0.0

    carried, mouth_dv = [], {}
    jaw = in_mouth & (side < 0) & (np.abs(hh_co[:, 0] - cx) < half_w * 0.5)  # lower lip middle: carries the lower teeth
    for k, dlt in deltas.items():
        dl = dlt * S * s  # donor units -> aligned head units
        dv = (dl[tris[face_idx]] * bary[:, :, None]).sum(1) * fall[:, None]
        if np.abs(dv).max() < 1e-5:
            continue
        dv = laplacian(dv, edges_h, np.ones(len(dv)), 12)  # no crumples from nearest-surface noise
        if np.abs(dv).max() < 1e-5:
            continue
        add_key(k, dv)
        carried.append(k)
        mouth_dv[k] = dv[jaw].mean(0) if jaw.any() else np.zeros(3)

    # 3b. kit keys for what the donor cannot move on this head (5:4:7h)
    eyes = _eye_specs()
    # blink: kit lid shells on lid bones (below), measured from the kit eye openings
    lid_specs = []
    rgb_h = _vertex_rgb(rh)
    for (c, r), sd in zip(sorted(eyes, key=lambda e: -e[0][0]), ("L", "R")):
        rng_ph, lines = _lid_lines(hh_co, c, r)
        d = hh_co - c
        L_ = np.linalg.norm(d, axis=1)
        th = np.arcsin(np.clip(d[:, 2] / np.maximum(L_, 1e-9), -1, 1))
        ph = np.arctan2(d[:, 0], -d[:, 1])
        tp, _ = lines(ph)
        lid_skin = (-d[:, 1] > 0.3 * r) & (L_ > r) & (L_ < 1.2 * r) & (th > tp + 0.15) & (th < tp + 0.5) & (ph > rng_ph[0]) & (ph < rng_ph[1])
        lid_specs.append((sd, c, r, _lid_shell(f"lid_{sd}", c, r, rng_ph, lines, np.median(rgb_h[lid_skin], 0))))
    # brows: B's brows are painted, so brow geometry goes over them; brows-up lifts brow skin and geometry
    nrm = np.empty(len(hh_co) * 3)
    rh.data.vertices.foreach_get("normal", nrm)
    nrm = nrm.reshape(-1, 3) @ np.array(rh.matrix_world)[:3, :3].T
    nrm /= np.linalg.norm(nrm, axis=1)[:, None] + 1e-12
    bmask, bcol = _brows(rh, hh_co, eyes)
    brows, broot = _brow_strands(rh, hh_co, nrm, bmask, eyes, bcol, np.random.default_rng(7))
    above = _smoothstep((hh_co[:, 2] - (min(c[2] + 0.9 * r for c, r in eyes))) / 0.012)
    wb = _region_falloff(hh_co, np.flatnonzero(bmask), 0.009, edges_h) * above
    lift = np.zeros_like(hh_co)
    lift[:, 2] = 0.0042 * wb
    lift[:, 1] = -0.0006 * wb
    add_key("kit_brows_up", lift)
    brows.shape_key_add(name="Basis", from_mix=False)
    kb = brows.shape_key_add(name="kit_brows_up", from_mix=False)
    bco = np.array([v.co[:] for v in brows.data.vertices])
    kb.data.foreach_set("co", (bco + lift[broot]).ravel())
    # M: the lips press together and roll in a little at the seam
    wl = _region_falloff(hh_co, np.flatnonzero(lip_r), 0.003, edges_h, iters=4) * (np.abs(hh_co[:, 0] - cx) < half_w + 0.01)
    press = np.zeros_like(hh_co)
    dz_l = hh_co[:, 2] - line(hh_co[:, 0])
    wl *= 1 - _smoothstep(np.abs(dz_l) / 0.014)  # lips only, not the pink nose tip
    press[:, 2] = -dz_l * 0.45 * wl
    press[:, 1] = 0.0008 * wl * _smoothstep(np.abs(dz_l) / 0.003)
    add_key("kit_lips_press", press)
    # lower teeth ride with the lower lip on each donor mouth key; the tongue stays at rest
    tl = next((o for o in rigid if o.name.startswith("teeth_lower")), None)
    if tl is not None:
        tl.shape_key_add(name="Basis", from_mix=False)
        tl_inv = np.array(tl.matrix_world.inverted())[:3, :3]
        tco = np.array([v.co[:] for v in tl.data.vertices])
        for k, dv in mouth_dv.items():
            if np.linalg.norm(dv) > 5e-4:
                kb = tl.shape_key_add(name=k, from_mix=False)
                kb.data.foreach_set("co", (tco + 0.8 * dv @ tl_inv.T).ravel())
    rigid.append(brows)
    # B's mouth cavity: its lower half drops with the lower lip, so the open mouth shows no gap below it
    cav_o = next((o for o in rigid if o.name.startswith("mouth_cavity")), None)
    if cav_o is not None:
        cav_o.shape_key_add(name="Basis", from_mix=False)
        c_inv = np.array(cav_o.matrix_world.inverted())[:3, :3]
        cco = np.array([v.co[:] for v in cav_o.data.vertices])
        cz = _world(cav_o)[:, 2]
        tcz = np.clip((cz.mean() - cz) / (cz.max() - cz.mean()), 0, 1)[:, None]
        cco[:, 0] *= 1.45  # wide enough to back the lip corners too (B's spans 0.7 of the seam)
        for k, dv in mouth_dv.items():
            if np.linalg.norm(dv) > 5e-4:
                kb = cav_o.shape_key_add(name=k, from_mix=False)
                kb.data.foreach_set("co", (cco + (tcz * dv) @ c_inv.T).ravel())
        cav_o.data.shape_keys.key_blocks["Basis"].data.foreach_set("co", cco.ravel())
        cav_o.data.vertices.foreach_set("co", cco.ravel())

    for o in [rb, rh, *rigid]:
        mw = o.matrix_world.copy()
        o.parent = arm
        if o not in (rb, rh):
            o.parent_type, o.parent_bone = "BONE", "head"
        bpy.context.view_layer.update()
        o.matrix_world = mw
    for o in [rb, rh]:
        am = o.modifiers.new("Armature", "ARMATURE")
        am.object = arm
    # lid bones under the head bone, at each eye centre, pointing up (local x = world x): +LID_OPEN closes the lid
    bpy.context.view_layer.objects.active = arm
    for o in bpy.context.selected_objects:
        o.select_set(False)
    arm.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    ainv = np.array(arm.matrix_world.inverted())
    for sd, c, r, _ in lid_specs:
        eb = arm.data.edit_bones.new(f"lid_{sd}")
        hl = ainv[:3, :3] @ c + ainv[:3, 3]
        eb.head = tuple(hl)
        eb.tail = tuple(hl + ainv[:3, :3] @ np.array([0, 0, 1.5 * r]))
        eb.roll = 0.0
        eb.parent = arm.data.edit_bones["head"]
        eb.use_deform = False
    bpy.ops.object.mode_set(mode="OBJECT")
    for sd, c, r, lid in lid_specs:
        mw = lid.matrix_world.copy()
        lid.parent = arm
        lid.parent_type, lid.parent_bone = "BONE", f"lid_{sd}"
        bpy.context.view_layer.update()
        lid.matrix_world = mw
        arm.pose.bones[f"lid_{sd}"].rotation_mode = "XYZ"
    bpy.context.view_layer.update()
    arm.name = "ada_rig"
    for idb in list(bpy.data.objects) + list(bpy.data.meshes) + list(bpy.data.armatures):
        for kk in [kk for kk in idb.keys() if kk.lower().startswith("mpfb")]:
            del idb[kk]

    OUT_DIR.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    try:
        bpy.ops.file.pack_all()
    except RuntimeError:
        pass
    outs = {}
    for pose, vals in POSES.items():
        for o in [o for o in bpy.data.objects if o.type == "MESH" and o.data.shape_keys]:
            for kb in o.data.shape_keys.key_blocks[1:]:
                kb.value = vals.get(kb.name, 0.0)
        for sd, *_ in lid_specs:  # kit_blink_<side>: 0 open .. 1 closed, on the lid bone
            arm.pose.bones[f"lid_{sd}"].rotation_euler = (LID_OPEN * vals.get(f"kit_blink_{sd}", 0.0), 0, 0)
        f = OUT_DIR / f"{stem(version)}_{pose}.blend"
        bpy.ops.wm.save_as_mainfile(filepath=str(f), compress=True, copy=True)
        outs[pose] = str(f)
    info = {"blends": outs, "donor_scale": s, "head_align_scale": S.tolist(), "shape_keys": carried,
            "bones": len(arm.data.bones), "landmarks": landmarks, "head_far_frac": float((fall < 1).mean()),
            "seam_z": seam_z, "seam_z_B": seam_b, "crease": crease.tolist(), "seam_edges": n_cut, "brow_verts": int(bmask.sum()), "brow_strand_faces": len(brows.data.polygons),
            "eyes": [[c.tolist(), r] for c, r in eyes], "src": str(src), "version": version, "head_verts": len(hh_co), "body_verts": len(hb_co)}
    (OUT_DIR / f"rigtest{version}.json").write_text(json.dumps(info, indent=2))
    return info


def contact_sheet(names: list[str], out: Path, version: int = 2, src: str = "B_parts3") -> Path:
    """Labelled face crops of the expression portraits (5:4:7h)."""
    from PIL import Image, ImageDraw

    from ..fidelity import _font

    root = out.parent
    cells = []
    for n in names:
        im = Image.open(root / f"{stem(version)}_{n}" / "portrait.png").convert("RGB")
        w, h = im.size
        im = im.crop((int(w * 0.28), int(h * 0.12), int(w * 0.72), int(h * 0.52))).resize((400, 364), Image.LANCZOS)
        cells.append((n, im))
    cols = min(5, len(cells))
    rows = (len(cells) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * 410 + 10, rows * 404 + 60), (22, 22, 22))
    d = ImageDraw.Draw(sheet)
    d.text((10, 14), f"Ada ({src} head): MPFB face units + kit lid/brow/lip keys, visemes and expressions (5:4:7h)", fill=(235, 235, 235), font=_font(22))
    for i, (n, im) in enumerate(cells):
        x, y = 10 + (i % cols) * 410, 60 + (i // cols) * 404
        sheet.paste(im, (x, y))
        d.text((x + 6, y + 366), n, fill=(240, 240, 240), font=_font(24))
    sheet.save(out, quality=86, optimize=True)
    return out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="rigtest", description="MPFB donor rig/shape transfer test (Bible 5:4:7h)")
    ap.add_argument("--src", default=str(DEFAULT_SRC))
    ap.add_argument("--render", action="store_true")
    ap.add_argument("--samples", type=int, default=48)
    ap.add_argument("--version", type=int, default=2, help="round number: blends/renders ada_expr<N>_<pose>")
    ap.add_argument("--inproc", action="store_true", help=argparse.SUPPRESS)
    a = ap.parse_args(argv)
    if a.inproc:
        print("RIGTEST " + json.dumps(build(Path(a.src), a.version)))
        return 0
    r = subprocess.run([sys.executable, "-m", "dma_studio.sprint.rigtest", "--inproc", "--src", a.src, "--version", str(a.version)], cwd=STUDIO, capture_output=True, text=True)
    line = next((ln for ln in r.stdout.splitlines() if ln.startswith("RIGTEST ")), None)
    if r.returncode or not line:
        sys.stderr.write(r.stdout[-3000:] + r.stderr[-3000:])
        return 1
    info = json.loads(line[8:])
    print(json.dumps(info, indent=2))
    if a.render:
        from .. import fidelity
        from ..recipe import load

        recipe = load("castle_library_cafe")
        src = Path(a.src).stem
        for pose, f in info["blends"].items():
            print(fidelity.render_candidate(recipe, "ada", f"{stem(a.version)}_{pose}", Path(f), samples=a.samples, note=f"MPFB donor rig + face units + kit keys on the {src} head: {pose} (5:4:7h)"))
        sheet = "expressions.jpg" if a.version == 1 else f"expressions{a.version}.jpg"
        print(contact_sheet(list(info["blends"]), fidelity.lookdev_dir(recipe, "ada") / sheet, a.version, src))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
