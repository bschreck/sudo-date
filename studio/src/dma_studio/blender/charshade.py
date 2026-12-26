"""Character shading kit: real eyes and skin, hair and cloth shading for generated characters.

Implements 5:4:7d (look-dev shading). Image-to-3D characters arrive as one fused mesh with one
baked colour texture, eyes painted on and a single matte material; under Cycles they read as
clay. This module is the free layer every candidate can share:

* `locate_eyes` finds the painted eyes from data: it ray-casts a front orthographic grid over
  the head, samples the baked texture at every hit, finds the two white-and-dark eye openings
  in the face and returns their 3D centres, an eyeball radius and the iris colour.
* `real_eyes` builds eyeballs (veined sclera, procedural fibred iris with a limbal ring and a
  recessed iris plane, dark pupil) inside a clear refracting cornea shell, carves the painted
  eye into a socket so the lids wrap the ball, and parents everything to the head bone.
* `skin_hair_cloth` splits the single material by HSV masks of the texture, gated by body
  region (head, hands, legs from the skin weights), into skin (subsurface), hair (coat, sheen,
  anisotropy along the strands, strand bump), wool and knit (sheen, fuzz), leather and suede,
  and de-lights the base colour by flattening low-frequency luminance per material kind.
* `prepare` / `preparer` combine both as a look-dev `prepare(objs)` hook.

Everything is node-based and procedural; per-vertex data lives in mesh attributes, and the
only image written (the locator's debug view) goes to the cache.
"""

from __future__ import annotations

import colorsys
import math
from pathlib import Path

import bmesh
import bpy
import numpy as np
from mathutils import Matrix, Vector
from mathutils.bvhtree import BVHTree

# ------------------------------------------------------------------ helpers


def _mesh(objs) -> bpy.types.Object:
    meshes = [o for o in objs if o.type == "MESH" and not o.get("charshade")]
    return max(meshes, key=lambda o: len(o.data.vertices))


def _armature(objs):
    return next((o for o in objs if o.type == "ARMATURE"), None)


def _texture(ob) -> bpy.types.Image | None:
    for m in ob.data.materials:
        if m is None or not m.use_nodes:
            continue
        for n in m.node_tree.nodes:
            if n.type == "TEX_IMAGE" and n.image is not None:
                return n.image
    return None


def _pixels(img: bpy.types.Image) -> np.ndarray:
    """Texture as an (h, w, 3) float array in display (sRGB) values, row 0 at v = 0."""
    w, h = img.size
    buf = np.empty(w * h * img.channels, dtype=np.float32)
    img.pixels.foreach_get(buf)
    px = buf.reshape(h, w, img.channels)[..., :3]
    if img.is_float or img.colorspace_settings.name.lower() not in ("srgb", "srgb - texture"):
        px = np.clip(px, 0, 1) ** (1 / 2.2)
    return px


def _sample(px: np.ndarray, uv: np.ndarray) -> np.ndarray:
    h, w, _ = px.shape
    x = np.clip((uv[:, 0] % 1.0) * w, 0, w - 1).astype(int)
    y = np.clip((uv[:, 1] % 1.0) * h, 0, h - 1).astype(int)
    return px[y, x]


def _hsv(rgb: np.ndarray) -> np.ndarray:
    r, g, b = rgb[..., 0], rgb[..., 1], rgb[..., 2]
    mx, mn = rgb.max(-1), rgb.min(-1)
    d = mx - mn
    h = np.zeros_like(mx)
    nz = d > 1e-6
    rm = nz & (mx == r)
    gm = nz & (mx == g) & ~rm
    bm = nz & ~rm & ~gm
    h[rm] = ((g - b)[rm] / d[rm]) % 6
    h[gm] = (b - r)[gm] / d[gm] + 2
    h[bm] = (r - g)[bm] / d[bm] + 4
    s = np.where(mx > 1e-6, d / np.maximum(mx, 1e-6), 0)
    return np.stack([h * 60.0, s, mx], -1)


def _srgb_to_lin(c):
    c = np.asarray(c, dtype=float)
    return np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)


def _rgb(c) -> tuple[float, float, float]:
    """Hex or sRGB 0-1 tuple to a linear RGB tuple."""
    if isinstance(c, str):
        c = c.lstrip("#")
        c = tuple(int(c[i : i + 2], 16) / 255 for i in (0, 2, 4))
    return tuple(float(x) for x in _srgb_to_lin(c[:3]))


def _components(mask: np.ndarray) -> tuple[np.ndarray, int]:
    """4-connected component labels of a boolean mask (no scipy in the studio venv)."""
    h, w = mask.shape
    lab = np.zeros((h, w), dtype=np.int32)
    n = 0
    ys, xs = np.nonzero(mask)
    for y0, x0 in zip(ys, xs):
        if lab[y0, x0]:
            continue
        n += 1
        stack = [(y0, x0)]
        lab[y0, x0] = n
        while stack:
            y, x = stack.pop()
            for yy, xx in ((y + 1, x), (y - 1, x), (y, x + 1), (y, x - 1)):
                if 0 <= yy < h and 0 <= xx < w and mask[yy, xx] and not lab[yy, xx]:
                    lab[yy, xx] = n
                    stack.append((yy, xx))
    return lab, n


def _dilate(m: np.ndarray, k: int = 1) -> np.ndarray:
    out = m.copy()
    for _ in range(k):
        o = out.copy()
        o[1:] |= out[:-1]
        o[:-1] |= out[1:]
        o[:, 1:] |= out[:, :-1]
        o[:, :-1] |= out[:, 1:]
        out = o
    return out


def _erode(m: np.ndarray, k: int = 1) -> np.ndarray:
    return ~_dilate(~m, k)


def _fill_holes(m: np.ndarray) -> np.ndarray:
    lab, n = _components(~m)
    border = set(np.unique(np.concatenate([lab[0], lab[-1], lab[:, 0], lab[:, -1]]))) - {0}
    return m | ~np.isin(lab, list(border)) & (lab > 0)


def weld(ob) -> None:
    """Merge the vertices glTF import split along UV seams (UVs stay per corner), so smoothing,
    carving and shading see one continuous surface; normals become plain smooth normals."""
    if ob.get("charshade_welded"):
        return
    me = ob.data
    bm = bmesh.new()
    bm.from_mesh(me)
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    bm.to_mesh(me)
    bm.free()
    if me.has_custom_normals:
        with bpy.context.temp_override(object=ob, active_object=ob, selected_objects=[ob]):
            bpy.ops.mesh.customdata_custom_splitnormals_clear()
    for p in me.polygons:
        p.use_smooth = True
    ob["charshade_welded"] = True


# ------------------------------------------------------------------ body regions

_HEAD = ("head", "neck")
_HANDS = ("hand", "thumb", "index", "middle", "ring", "pinky", "finger")
_LEGS = ("leg", "foot", "toe", "knee", "calf", "thigh")


def _region_weights(ob, arm) -> np.ndarray:
    """(n_verts, 3) soft membership in head, hands and legs, from skin weights or height."""
    me = ob.data
    n = len(me.vertices)
    co = np.empty(n * 3, dtype=np.float32)
    me.vertices.foreach_get("co", co)
    co = co.reshape(n, 3)
    reg = np.zeros((n, 3), dtype=np.float32)
    groups = {g.index: g.name.lower() for g in ob.vertex_groups}
    kind = {}
    for i, name in groups.items():
        tail = name.split(":")[-1]
        if any(k in tail for k in _HANDS):
            kind[i] = 1
        elif any(k in tail for k in _HEAD) and "upleg" not in tail:
            kind[i] = 0
        elif any(k in tail for k in _LEGS):
            kind[i] = 2
    if arm is not None and kind:
        for v in me.vertices:
            for g in v.groups:
                k = kind.get(g.group)
                if k is not None:
                    reg[v.index, k] += g.weight
        reg = np.clip(reg, 0, 1)
    else:
        z = co[:, 2]
        lo, hi = z.min(), z.max()
        t = (z - lo) / max(hi - lo, 1e-6)
        reg[:, 0] = np.clip((t - 0.80) / 0.04, 0, 1)
        reg[:, 2] = np.clip((0.45 - t) / 0.05, 0, 1)
    return reg


# ------------------------------------------------------------------ eye locator


def _front_grid(ob, res: int = 640):
    """Ray-cast a front orthographic grid (looking +y) over the head; colour, depth and hit mask."""
    dg = bpy.context.evaluated_depsgraph_get()
    ev = ob.evaluated_get(dg)
    me = ev.to_mesh()
    me.calc_loop_triangles()
    mw = ev.matrix_world
    verts = [mw @ v.co for v in me.vertices]
    tris = [tuple(t.vertices) for t in me.loop_triangles]
    tri_loops = [tuple(t.loops) for t in me.loop_triangles]
    uvl = me.uv_layers.active.data
    uvs = np.empty(len(uvl) * 2, dtype=np.float32)
    uvl.foreach_get("uv", uvs)
    uvs = uvs.reshape(-1, 2)
    bvh = BVHTree.FromPolygons(verts, tris)
    vz = np.array([v.z for v in verts])
    vx = np.array([v.x for v in verts])
    vy = np.array([v.y for v in verts])
    top = vz.max()
    height = top - vz.min()
    # Head box: the top ~16% of the figure, centred on the head's own x.
    hz0 = top - 0.17 * height
    sel = vz > hz0
    cx = float(np.median(vx[sel]))
    half = 0.6 * (top - hz0)
    zc = top - (top - hz0) * 0.55
    x0, x1, z0, z1 = cx - half, cx + half, zc - half, zc + half
    ymin = float(vy.min()) - 0.5
    img = np.zeros((res, res, 3), dtype=np.float32)
    pos = np.zeros((res, res, 3), dtype=np.float32)
    hit = np.zeros((res, res), dtype=bool)
    tex = _texture(ob)
    px = _pixels(tex) if tex is not None else None
    d = Vector((0, 1, 0))
    for j in range(res):
        z = z1 - (j + 0.5) / res * (z1 - z0)
        for i in range(res):
            x = x0 + (i + 0.5) / res * (x1 - x0)
            loc, nrm, idx, dist = bvh.ray_cast(Vector((x, ymin, z)), d)
            if loc is None:
                continue
            hit[j, i] = True
            pos[j, i] = loc
            a, b, c = (verts[k] for k in tris[idx])
            # barycentric weights of loc in the triangle
            v0, v1, v2 = b - a, c - a, loc - a
            d00, d01, d11 = v0.dot(v0), v0.dot(v1), v1.dot(v1)
            d20, d21 = v2.dot(v0), v2.dot(v1)
            den = d00 * d11 - d01 * d01 or 1e-12
            wb = (d11 * d20 - d01 * d21) / den
            wc = (d00 * d21 - d01 * d20) / den
            wa = 1 - wb - wc
            la, lb, lc = tri_loops[idx]
            uv = uvs[la] * wa + uvs[lb] * wb + uvs[lc] * wc
            if px is not None:
                img[j, i] = _sample(px, uv[None])[0]
    ev.to_mesh_clear()
    return img, pos, hit, (x0, x1, z0, z1)


def locate_eyes(objs, res: int = 640, debug_path: Path | None = None) -> dict:
    """Find the painted eyes: {'left', 'right' (world xyz), 'radius', 'iris_color' (sRGB), 'iris_frac'}.

    `left` is the character's left eye (screen right in the front view, +x).
    """
    ob = _mesh(objs)
    img, pos, hit, (x0, x1, z0, z1) = _front_grid(ob, res)
    hsv = _hsv(img)
    H, S, V = hsv[..., 0], hsv[..., 1], hsv[..., 2]
    skin = hit & ((H < 38) | (H > 340)) & (S > 0.15) & (S < 0.7) & (V > 0.55)
    # Face: the biggest skin region in the head view (eyes and brows punch holes in it, so fill
    # them); its height is capped near its width so a bare neck below cannot stretch it.
    slab, sn = _components(_erode(skin, 1))
    if not sn:
        raise RuntimeError("charshade.locate_eyes: no face found in the front view")
    big = 1 + int(np.argmax(np.bincount(slab.ravel(), minlength=sn + 1)[1:]))
    fys, fxs = np.nonzero(slab == big)
    fx0, fx1, fy0 = int(fxs.min()), int(fxs.max()), int(fys.min())
    fw = fx1 - fx0 + 1
    fh = min(int(fys.max()) - fy0 + 1, int(1.35 * fw))
    fy1 = fy0 + fh - 1
    if fw < res * 0.15:
        raise RuntimeError("charshade.locate_eyes: face region too small in the front view")
    face = np.zeros_like(hit)
    face[fy0 : fy1 + 1, fx0 : fx1 + 1] = True
    white = hit & face & (((S < 0.22) & (V > 0.62)) | ((S < 0.3) & (V > 0.8)))
    dark = hit & face & (V < 0.42)
    irisish = hit & face & (S > 0.6) & (V < 0.7)
    opening = _dilate(white, 1) | dark
    lab, n = _components(opening & face)
    cands = []
    for k in range(1, n + 1):
        m = lab == k
        nw = int((m & white).sum())
        nd = int((m & dark).sum())
        if nw < 6 or nd < 6:
            continue
        ys, xs = np.nonzero(m)
        c = {"k": k, "nw": nw, "nd": nd, "cx": xs.mean(), "cy": ys.mean(), "w": np.ptp(xs) + 1, "h": np.ptp(ys) + 1}
        # Eyes sit in the upper-middle band of the face and are well under half its width.
        if not (fy0 + 0.2 * fh <= c["cy"] <= fy0 + 0.72 * fh) or c["w"] > 0.45 * fw or c["w"] < 0.05 * fw:
            continue
        cands.append(c)
    if len(cands) < 2:
        raise RuntimeError(f"charshade.locate_eyes: found {len(cands)} eye openings, need 2")
    mid = 0.5 * (fx0 + fx1)
    best, score = None, -1e9
    for a in cands:
        for b in cands:
            if not a["cx"] < mid < b["cx"]:
                continue
            gap = b["cx"] - a["cx"]
            if not (0.22 * fw <= gap <= 0.7 * fw) or abs(a["cy"] - b["cy"]) > 0.1 * fh:
                continue
            if abs(0.5 * (a["cx"] + b["cx"]) - mid) > 0.12 * fw or max(a["nw"], b["nw"]) > 3.5 * min(a["nw"], b["nw"]):
                continue
            sym = abs((mid - a["cx"]) - (b["cx"] - mid)) + abs(a["cy"] - b["cy"])
            s = min(a["nw"], b["nw"]) + 0.5 * min(a["nd"], b["nd"]) - 4 * sym
            if s > score:
                best, score = (a, b), s
    if best is None:
        raise RuntimeError("charshade.locate_eyes: no symmetric pair of eye openings")
    px_size = (x1 - x0) / res
    out = {}
    radii, ifr, cols_ = [], [], []
    masks = {}
    for side, c in zip(("right", "left"), best):  # screen left = character's right
        m = lab == c["k"]
        # Grow the opening through the iris colour (the iris often touches the lower lid).
        for _ in range(12):
            m = m | (_dilate(m, 1) & (irisish | dark))
        m = _erode(_fill_holes(_dilate(m, 2)), 2)
        masks[side] = m
        mys, mxs = np.nonzero(m)
        # Pupil: the disc that is darkest inside and least skin-like around it (lash lines have skin
        # on one side), scanned over the opening.
        rp = max(2, int(round(0.18 * (np.ptp(mys) + 1))))
        oy, ox = np.mgrid[-2 * rp : 2 * rp + 1, -2 * rp : 2 * rp + 1]
        rr = np.hypot(oy, ox)
        disc_o = list(zip(oy[rr <= rp], ox[rr <= rp]))
        ring_o = list(zip(oy[(rr > rp * 1.3) & (rr <= rp * 2)], ox[(rr > rp * 1.3) & (rr <= rp * 2)]))
        darkf = (m & dark).astype(np.float32)
        skinf = (skin & ~m).astype(np.float32)
        y0_, y1_, x0_, x1_ = mys.min(), mys.max() + 1, mxs.min(), mxs.max() + 1

        def box_mean(arr, offs):
            acc = np.zeros((y1_ - y0_, x1_ - x0_), dtype=np.float32)
            for dy, dx in offs:
                acc += arr[np.clip(np.arange(y0_, y1_) + dy, 0, res - 1)][:, np.clip(np.arange(x0_, x1_) + dx, 0, res - 1)]
            return acc / len(offs)

        score = box_mean(darkf, disc_o) - 1.5 * box_mean(skinf, ring_o)
        score[~m[y0_:y1_, x0_:x1_]] = -9
        j, i = np.unravel_index(int(np.argmax(score)), score.shape)
        j, i = int(j + y0_), int(i + x0_)
        yy, xx = np.mgrid[0:res, 0:res]
        near = ((yy - j) ** 2 + (xx - i) ** 2 <= (1.4 * rp) ** 2) & m & dark
        if near.sum() > 4:
            ny, nx = np.nonzero(near)
            j, i = int(round(ny.mean())), int(round(nx.mean()))
        # Pupil width along its row; a painted iris is about 2.3 pupils wide.
        lo_i = hi_i = i
        while lo_i > 0 and dark[j, lo_i - 1] and i - lo_i < 3 * rp:
            lo_i -= 1
        while hi_i < res - 1 and dark[j, hi_i + 1] and hi_i - i < 3 * rp:
            hi_i += 1
        pupil_half = 0.5 * (hi_i - lo_i + 1)
        iris_half_px = pupil_half / 0.43
        iris_half = iris_half_px * px_size
        iris_disc = ((yy - j) ** 2 + (xx - i) ** 2) <= iris_half_px**2
        m = m | (iris_disc & ((V < 0.75) | white))
        # What the eyeball replaces: the painted white and iris, not the lash lines (they stay on the lids).
        # The painted corners and lower lash line go too; the upper lash line stays on the lid.
        low = (yy >= j - 0.35 * iris_half_px) & dark
        carve = _dilate(m & (white | iris_disc | low), 1) & m
        # The upper lid comes down over the top of the iris as a dark lid-and-lash band (the
        # painted cartoon opening is wider than a modelled lid would show).
        lid = carve & (yy < j - 0.55 * iris_half_px)
        masks[side] = carve & ~lid
        masks[f"{side}_lid"] = _dilate(lid, 1) | (m & ~carve & (yy < j))
        mys, mxs = np.nonzero(m)
        open_half = 0.5 * (np.ptp(mxs) + 1) * px_size
        r = max(open_half * 0.9, iris_half / 0.75)
        surf = Vector(pos[j, i])
        centre = surf + Vector((0, 0.85 * r, 0))
        out[side] = tuple(centre)
        radii.append(r)
        # Painted cartoon irises fill the opening; a modelled one reads better a little smaller.
        ifr.append(min(0.62, 0.85 * iris_half / r))
        # Iris colour: iris-coloured pixels within the iris disc, without the pupil or speculars.
        dk = iris_disc & m & (irisish | dark)
        cv = img[dk]
        vv = cv.max(-1)
        keep = (vv > np.percentile(vv, 40)) & (vv < np.percentile(vv, 95))
        cols_.append(np.median(cv[keep] if keep.any() else cv, 0))
        out[f"{side}_pixel"] = (i, j)
        out[f"{side}_open_px"] = (int(np.ptp(mxs) + 1), int(np.ptp(mys) + 1))
    r = float(np.mean(radii))
    face_w = fw * px_size
    if not 0.04 * face_w <= r <= 0.2 * face_w:
        raise RuntimeError(f"charshade.locate_eyes: eye radius {r:.4f} m implausible for a {face_w:.3f} m face")
    out["radius"] = r
    out["iris_frac"] = float(np.mean(ifr))
    ic = np.mean(cols_, 0)
    ic = 0.85 * (0.75 * ic + 0.25 * ic.mean())  # the painted iris colour is lit; take some saturation out
    out["iris_color"] = tuple(float(x) for x in ic)
    out["_front"] = (img, pos, hit, masks, (x0, x1, z0, z1))
    if debug_path is not None:
        from PIL import Image

        dbg = (np.clip(img, 0, 1) * 255).astype(np.uint8)
        for side in ("left", "right"):
            dbg[_dilate(masks[side], 1) & ~masks[side]] = (0, 255, 0)
            dbg[masks[f"{side}_lid"]] = (dbg[masks[f"{side}_lid"]] * 0.5 + np.array([0, 0, 127])).astype(np.uint8)
            i, j = out[f"{side}_pixel"]
            dbg[max(0, j - 2) : j + 3, max(0, i - 2) : i + 3] = (255, 0, 255)
        debug_path.parent.mkdir(parents=True, exist_ok=True)
        Image.fromarray(dbg).save(debug_path)
    return out


# ------------------------------------------------------------------ node helpers


class _Nodes:
    def __init__(self, mat: bpy.types.Material):
        self.nt = mat.node_tree
        self.x = 0

    def new(self, kind: str, **props):
        n = self.nt.nodes.new(kind)
        n.location = (self.x, 0)
        self.x -= 10
        for k, v in props.items():
            setattr(n, k, v)
        return n

    def link(self, a, b):
        self.nt.links.new(a, b)

    def set(self, sock, x):
        if x is None:
            return
        if isinstance(x, bpy.types.NodeSocket):
            self.link(x, sock)
        else:
            sock.default_value = x

    def math(self, op, a, b=None, clamp=False):
        n = self.new("ShaderNodeMath", operation=op, use_clamp=clamp)
        self.set(n.inputs[0], a)
        if b is not None:
            self.set(n.inputs[1], b)
        return n.outputs[0]

    def vmath(self, op, a, b=None):
        n = self.new("ShaderNodeVectorMath", operation=op)
        self.set(n.inputs[0], a)
        if b is not None:
            self.set(n.inputs[1], b)
        return n.outputs["Value" if op in ("LENGTH", "DOT_PRODUCT", "DISTANCE") else "Vector"]

    def smooth(self, x, lo, hi):
        n = self.new("ShaderNodeMapRange", interpolation_type="SMOOTHSTEP")
        self.set(n.inputs["Value"], x)
        n.inputs["From Min"].default_value = lo
        n.inputs["From Max"].default_value = hi
        return n.outputs["Result"]

    def mix(self, fac, a, b, blend="MIX"):
        n = self.new("ShaderNodeMix", data_type="RGBA", blend_type=blend)
        ins = [i for i in n.inputs if i.type in ("RGBA", "VALUE") and i.enabled]
        fac_s = next(i for i in n.inputs if i.name == "Factor" and i.type == "VALUE")
        a_s = next(i for i in n.inputs if i.name == "A" and i.type == "RGBA")
        b_s = next(i for i in n.inputs if i.name == "B" and i.type == "RGBA")
        del ins
        self.set(fac_s, fac)
        self.set(a_s, a if not isinstance(a, tuple) or len(a) == 4 else (*a, 1.0))
        self.set(b_s, b if not isinstance(b, tuple) or len(b) == 4 else (*b, 1.0))
        return next(o for o in n.outputs if o.type == "RGBA")

    def bsdf(self, **vals):
        n = self.new("ShaderNodeBsdfPrincipled")
        for k, v in vals.items():
            if k in n.inputs:
                self.set(n.inputs[k], v)
        return n

    def mix_shader(self, fac, a, b):
        n = self.new("ShaderNodeMixShader")
        self.set(n.inputs[0], fac)
        self.link(a, n.inputs[1])
        self.link(b, n.inputs[2])
        return n.outputs[0]


# ------------------------------------------------------------------ eyes


def _eye_material(name: str, iris_rgb, iris_frac: float, pupil_frac: float) -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    N = _Nodes(mat)
    out = next(n for n in N.nt.nodes if n.type == "OUTPUT_MATERIAL")
    for n in list(N.nt.nodes):
        if n.name != out.name:
            N.nt.nodes.remove(n)
    tc = N.new("ShaderNodeTexCoord")
    sep = N.new("ShaderNodeSeparateXYZ")
    N.link(tc.outputs["Object"], sep.inputs[0])
    x, y, z = sep.outputs
    rho = N.vmath("LENGTH", N.vmath("MULTIPLY", tc.outputs["Object"], (1.0, 1.0, 0.0)))  # sin of angle from the axis
    front = N.smooth(z, 0.0, 0.05)
    t = N.math("DIVIDE", rho, iris_frac)  # 0 at the pupil centre, 1 at the iris rim
    ang = N.math("ARCTAN2", y, x)
    # Iris: radial fibres (noise stretched along the radius), a darker limbal ring, a lighter collarette.
    fib_co = N.new("ShaderNodeCombineXYZ")
    N.set(fib_co.inputs[0], N.math("MULTIPLY", ang, 9.0))
    N.set(fib_co.inputs[1], N.math("MULTIPLY", t, 1.2))
    fib = N.new("ShaderNodeTexNoise", noise_dimensions="2D")
    fib.inputs["Scale"].default_value = 6.0
    fib.inputs["Detail"].default_value = 6.0
    fib.inputs["Roughness"].default_value = 0.65
    N.link(fib_co.outputs[0], fib.inputs["Vector"])
    fib2_co = N.new("ShaderNodeCombineXYZ")
    N.set(fib2_co.inputs[0], N.math("MULTIPLY", ang, 30.0))
    N.set(fib2_co.inputs[1], N.math("MULTIPLY", t, 3.0))
    fib2 = N.new("ShaderNodeTexNoise", noise_dimensions="2D")
    fib2.inputs["Scale"].default_value = 3.0
    fib2.inputs["Detail"].default_value = 3.0
    N.link(fib2_co.outputs[0], fib2.inputs["Vector"])
    fibres = N.math("MULTIPLY", N.math("ADD", fib.outputs["Fac"], fib2.outputs["Fac"]), 0.5)
    lr, lg, lb = iris_rgb
    base = (lr, lg, lb, 1.0)
    dark = (lr * 0.25, lg * 0.22, lb * 0.2, 1.0)
    light = (min(1, lr * 1.6 + 0.012), min(1, lg * 1.5 + 0.008), min(1, lb * 1.3 + 0.003), 1.0)
    col = N.mix(N.smooth(fibres, 0.3, 0.75), dark, light)
    col = N.mix(0.45, base, col)
    # collarette: lighter ring just outside the pupil
    coll = N.math("MULTIPLY", N.smooth(t, pupil_frac, pupil_frac + 0.12), N.math("SUBTRACT", 1.0, N.smooth(t, pupil_frac + 0.15, pupil_frac + 0.35)))
    col = N.mix(N.math("MULTIPLY", coll, 0.3), col, light)
    limbal = N.smooth(t, 0.78, 0.98)
    col = N.mix(limbal, col, (lr * 0.12, lg * 0.1, lb * 0.09, 1.0))
    pupil = N.math("SUBTRACT", 1.0, N.smooth(t, pupil_frac - 0.03, pupil_frac + 0.02))
    col = N.mix(pupil, col, (0.004, 0.003, 0.003, 1.0))
    iris_m = N.math("MULTIPLY", N.math("SUBTRACT", 1.0, N.smooth(t, 0.97, 1.04)), front)
    # Sclera: warm off-white, pinker and a touch darker toward the back, faint veins at the edge.
    edge = N.smooth(z, 0.75, 0.05)
    scl = N.mix(edge, (0.80, 0.74, 0.68, 1.0), (0.66, 0.42, 0.38, 1.0))
    vein = N.new("ShaderNodeTexNoise")
    vein.inputs["Scale"].default_value = 4.0
    vein.inputs["Detail"].default_value = 8.0
    vein.inputs["Distortion"].default_value = 0.6
    N.link(tc.outputs["Object"], vein.inputs["Vector"])
    vline = N.math("SUBTRACT", 1.0, N.smooth(N.math("ABSOLUTE", N.math("SUBTRACT", vein.outputs["Fac"], 0.5)), 0.0, 0.025))
    vmask = N.math("MULTIPLY", vline, N.math("MULTIPLY", edge, 0.55))
    scl = N.mix(vmask, scl, (0.55, 0.12, 0.10, 1.0))
    color = N.mix(iris_m, scl, col)
    bump_h = N.math("MULTIPLY", fibres, iris_m)
    bump = N.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.35
    bump.inputs["Distance"].default_value = 0.0005
    N.link(bump_h, bump.inputs["Height"])
    sss = N.math("MULTIPLY", N.math("SUBTRACT", 1.0, iris_m), 0.25)
    # The cornea carries the gloss; under it the iris is matte and the sclera only slightly glossy.
    spec = N.math("MULTIPLY", N.math("SUBTRACT", 1.0, iris_m), 0.3)
    rough = N.math("ADD", 0.35, N.math("MULTIPLY", iris_m, 0.4))
    b = N.bsdf(**{"Base Color": color, "Roughness": rough, "Subsurface Weight": sss, "Subsurface Scale": 0.002, "Subsurface Radius": (1.0, 0.4, 0.3), "Specular IOR Level": spec, "Normal": bump.outputs["Normal"]})
    N.link(b.outputs[0], out.inputs["Surface"])
    return mat


def _cornea_material(name: str) -> bpy.types.Material:
    mat = bpy.data.materials.new(name)
    mat.use_nodes = True
    N = _Nodes(mat)
    out = next(n for n in N.nt.nodes if n.type == "OUTPUT_MATERIAL")
    for n in list(N.nt.nodes):
        if n.name != out.name:
            N.nt.nodes.remove(n)
    glass = N.bsdf(**{"Base Color": (1, 1, 1, 1), "Roughness": 0.0, "IOR": 1.376, "Transmission Weight": 1.0, "Specular IOR Level": 0.6})
    clear = N.new("ShaderNodeBsdfTransparent")
    lp = N.new("ShaderNodeLightPath")
    # Shadow and diffuse-bounce rays pass straight through, so the cornea never darkens the iris.
    see_through = N.math("MAXIMUM", lp.outputs["Is Shadow Ray"], lp.outputs["Is Diffuse Ray"])
    s = N.mix_shader(see_through, glass.outputs[0], clear.outputs[0])
    N.link(s, out.inputs["Surface"])
    return mat


def _eyeball(name, centre: Vector, radius: float, look: Vector, iris_frac: float, mats) -> list[bpy.types.Object]:
    """Eyeball (with a recessed flat iris) and its cornea shell, local +z along `look`, unit radius scaled."""
    zi = math.sqrt(max(0.0, 1 - iris_frac**2))
    rot = look.normalized().to_track_quat("Z", "Y").to_matrix().to_4x4()
    mw = Matrix.Translation(centre) @ rot @ Matrix.Scale(radius, 4)
    obs = []
    for part in ("ball", "cornea"):
        bm = bmesh.new()
        bmesh.ops.create_uvsphere(bm, u_segments=64, v_segments=40, radius=0.985 if part == "ball" else 1.0)
        for v in bm.verts:
            c = v.co
            if part == "ball" and c.z > zi * 0.985:
                # Iris plane, slightly cupped, set back from the cornea.
                rr = math.hypot(c.x, c.y) / max(iris_frac, 1e-6)
                c.z = zi * 0.985 - 0.02 + 0.02 * rr * rr
            elif part == "cornea":
                s = math.hypot(c.x, c.y)
                if c.z > 0:
                    k = max(0.0, 1 - (s / (iris_frac * 1.08)) ** 2)
                    c.z += 0.09 * k * k
        me = bpy.data.meshes.new(f"{name}_{part}")
        bm.to_mesh(me)
        bm.free()
        for p in me.polygons:
            p.use_smooth = True
        me.materials.append(mats[part])
        ob = bpy.data.objects.new(f"{name}_{part}", me)
        ob["charshade"] = part
        bpy.context.scene.collection.objects.link(ob)
        ob.matrix_world = mw
        ob.visible_shadow = part == "ball"
        obs.append(ob)
    return obs


def _carve(ob, eyes: list[tuple[Vector, float]], masks=None, frame=None, res=None, look=Vector((0, -1, 0)), iris_frac: float = 0.55, lid=None) -> None:
    """Subdivide the eye regions, pull the painted opening into the eyeball, and lay the lids over it."""
    me = ob.data
    look = Vector(look).normalized()
    zi = math.sqrt(max(0.0, 1 - iris_frac**2)) * 0.985 - 0.02
    bm = bmesh.new()
    bm.from_mesh(me)
    for _ in range(2):
        bm.verts.ensure_lookup_table()
        near = set()
        for c, r in eyes:
            for e in bm.edges:
                if any((v.co - c).length < 1.7 * r for v in e.verts):
                    near.add(e)
        bmesh.ops.subdivide_edges(bm, edges=list(near), cuts=1, use_grid_fill=True, smooth=0.0)
    bmesh.ops.triangulate(bm, faces=[f for f in bm.faces if len(f.verts) > 4])

    def lookup(mask, p: Vector) -> bool:
        x0, x1, z0, z1 = frame
        i = int((p.x - x0) / (x1 - x0) * res)
        j = int((z1 - p.z) / (z1 - z0) * res)
        return 0 <= i < res and 0 <= j < res and bool(mask[j, i])

    def in_opening(p: Vector) -> bool | None:
        return None if masks is None else lookup(masks, p)

    ring = None if masks is None else _dilate(masks, 3)
    margin = None if masks is None else (lambda p: lookup(ring, p))

    bm.verts.ensure_lookup_table()
    sunk = np.zeros(len(bm.verts), dtype=np.float32)
    for c, r in eyes:
        for v in bm.verts:
            d = v.co - c
            L = d.length
            if L > 1.35 * r or d.y > 0.2 * r:  # only the front of the face around this eye
                continue
            on_lid = lid is not None and lookup(lid, v.co)
            inside = in_opening(v.co)
            if on_lid:
                inside = False
                sunk[v.index] = 0.85
            if inside is None:
                inside = L < r and d.y < -0.5 * r
            if inside:
                # Inside the ball, and behind the recessed iris plane where it faces forward.
                f = d.normalized().dot(look)
                lim = 0.93 if f <= 0.6 else min(0.93, (zi - 0.06) / f)
                if L > lim * r:
                    v.co = c + d.normalized() * lim * r
                    sunk[v.index] = 1.0
            elif L < 1.02 * r:
                # Lids rest on the ball; their margin darkens a little like a lash line.
                v.co = c + d.normalized() * 1.02 * r
                if margin is not None and margin(v.co):
                    sunk[v.index] = max(sunk[v.index], 0.3)
    bm.to_mesh(me)
    bm.free()
    # Socket walls (painted eye pulled in) are shaded as lid shadow by skin_hair_cloth.
    if "cs_socket" in me.color_attributes:
        me.color_attributes.remove(me.color_attributes["cs_socket"])
    a = me.color_attributes.new("cs_socket", "FLOAT_COLOR", "POINT")
    rgba = np.ones((len(me.vertices), 4), dtype=np.float32)
    rgba[:, :3] = sunk[:, None]
    a.data.foreach_set("color", rgba.ravel())
    for p in me.polygons:
        p.use_smooth = True


def real_eyes(
    objs,
    left,
    right,
    radius: float,
    iris_color="#5a3a22",
    look=(0, -1, 0),
    iris_frac: float = 0.55,
    pupil_frac: float = 0.4,
    carve: bool = True,
    _front=None,
) -> list[bpy.types.Object]:
    """Add real eyes at world-space centres `left`/`right` (the character's own sides) of `radius`.

    `iris_color` is hex or an sRGB 0-1 tuple; `look` is the gaze direction in world space at
    import (characters face -y); `iris_frac` is the iris radius over the eyeball radius and
    `pupil_frac` the pupil over the iris. With `carve`, the painted eye is pulled into a socket
    so the lids wrap the ball. Returns the new objects (parented to the head bone if any).
    """
    ob = _mesh(objs)
    arm = _armature(objs)
    weld(ob)
    iris_rgb = _rgb(iris_color)
    look = Vector(look)
    eyes = [(Vector(left), float(radius)), (Vector(right), float(radius))]
    if carve:
        if _front is not None:
            img, pos, hit, masks, frame = _front
            m = masks["left"] | masks["right"]
            lid = masks.get("left_lid", np.zeros_like(m)) | masks.get("right_lid", np.zeros_like(m))
            _carve(ob, eyes, m, frame, m.shape[0], look, iris_frac, lid=lid)
        else:
            _carve(ob, eyes, look=look, iris_frac=iris_frac)
    mats = {"ball": _eye_material("eye_ball", iris_rgb, iris_frac, pupil_frac), "cornea": _cornea_material("eye_cornea")}
    new = []
    for side, (c, r) in zip(("L", "R"), eyes):
        new += _eyeball(f"eye_{side}", c, r, look, iris_frac, mats)
    bpy.context.view_layer.update()
    head = None
    if arm is not None:
        head = next((b.name for b in arm.data.bones if b.name.lower().split(":")[-1] == "head"), None)
    for e in new:
        mw = e.matrix_world.copy()
        if head is not None:
            e.parent = arm
            e.parent_type = "BONE"
            e.parent_bone = head
        else:
            e.parent = ob
        bpy.context.view_layer.update()
        e.matrix_world = mw
    return new


# ------------------------------------------------------------------ skin, hair, cloth

# Material kinds: HSV ranges on the texture (degrees, 0-1, 0-1), gated by body region.
# `region`: head, hands, skin (head or hands), body (not head or hands), legs, any.
# `name` keys a hint into a palette of target colours (see skin_hair_cloth).
AUTO_HINTS: list[dict] = [
    {"name": "skin", "kind": "skin", "hue": (350, 32), "sat": (0.12, 0.62), "val": (0.45, 1.0), "region": "skin"},
    {"name": "hair", "kind": "hair", "hue": (8, 45), "sat": (0.3, 1.0), "val": (0.04, 0.62), "region": "head"},
    {"name": "coat", "kind": "leather", "hue": (19, 48), "sat": (0.45, 1.0), "val": (0.35, 1.0), "region": "body"},
    {"name": "shearling", "kind": "wool", "hue": (0, 360), "sat": (0.0, 0.36), "val": (0.58, 1.0), "region": "body"},
    {"name": "scarf", "kind": "knit", "hue": (340, 12), "sat": (0.28, 0.8), "val": (0.35, 1.0), "region": "body"},
    {"name": "sweater", "kind": "knit", "hue": (0, 360), "sat": (0.0, 0.28), "val": (0.22, 0.62), "region": "body"},
    {"name": "boots", "kind": "leather", "hue": (10, 40), "sat": (0.3, 1.0), "val": (0.2, 0.9), "region": "legs"},
]
_FINISH_KIND = {"hair": "hair", "leather": "leather", "velvet": "wool", "fabric": "knit"}
KINDS = ("cloth", "skin", "hair", "wool", "knit", "leather")


def _norm_hints(hints) -> list[dict]:
    if hints in (None, "auto"):
        return [dict(h) for h in AUTO_HINTS]
    out = []
    for h in hints:
        if not isinstance(h, dict):  # a recipe MaterialHint
            h = {"kind": _FINISH_KIND.get(h.finish, "cloth"), "hue": tuple(h.hue), "sat": tuple(h.sat), "val": tuple(h.val), "region": "any"}
        h = dict(h)
        h.setdefault("hue", (0, 360))
        h.setdefault("sat", (0, 1))
        h.setdefault("val", (0, 1))
        h.setdefault("region", "any")
        if h["kind"] not in KINDS:
            raise ValueError(f"charshade: unknown material kind {h['kind']!r}; one of {KINDS}")
        out.append(h)
    return out


def _region_np(reg: np.ndarray, name: str) -> np.ndarray:
    head, hands, legs = reg[..., 0], reg[..., 1], reg[..., 2]
    return {
        "head": head,
        "hands": hands,
        "skin": np.clip(head + hands, 0, 1),
        "body": np.clip(1 - head - hands, 0, 1) * (1 - legs),
        "legs": legs,
        "any": np.ones_like(head),
    }[name]


def _soft_range(x, lo, hi, w, wrap=False):
    if wrap and lo > hi:
        return np.maximum(_soft_range(x, lo, 360 + w, w), _soft_range(x, -w, hi, w))
    return np.clip((x - lo) / w + 1, 0, 1) * np.clip((hi - x) / w + 1, 0, 1)


def _classify_np(hsv: np.ndarray, reg: np.ndarray, hints) -> np.ndarray:
    """(n, len(KINDS)) weights, later hints win, remainder is plain cloth."""
    n = hsv.shape[0]
    w = np.zeros((n, len(KINDS)), dtype=np.float32)
    w[:, 0] = 1
    for h in hints:
        m = _soft_range(hsv[:, 0], *h["hue"], 6, wrap=True) * _soft_range(hsv[:, 1], *h["sat"], 0.04) * _soft_range(hsv[:, 2], *h["val"], 0.04)
        m = m * _region_np(reg, h["region"])
        w *= (1 - m)[:, None]
        w[:, KINDS.index(h["kind"])] += m
    return w


def _vertex_data(ob, arm, hints, delight: float, palette: dict | None = None):
    """Per-vertex region weights and de-lighting gain, written as colour attributes."""
    me = ob.data
    nv = len(me.vertices)
    reg = _region_weights(ob, arm)
    # Smooth the region weights a little so region seams fall softly.
    edges = np.empty(len(me.edges) * 2, dtype=np.int64)
    me.edges.foreach_get("vertices", edges)
    edges = edges.reshape(-1, 2)

    def smooth(vals, iters, same=None):
        vals = vals.copy()
        e = edges if same is None else edges[same[edges[:, 0]] == same[edges[:, 1]]]
        deg = np.bincount(e.ravel(), minlength=nv).astype(np.float32) + 1
        for _ in range(iters):
            acc = vals.copy()
            np.add.at(acc, e[:, 0], vals[e[:, 1]])
            np.add.at(acc, e[:, 1], vals[e[:, 0]])
            vals = acc / deg.reshape((-1,) + (1,) * (vals.ndim - 1))
        return vals

    reg = smooth(reg, 4)
    tex = _texture(ob)
    gain = np.ones(nv, dtype=np.float32)
    if tex is not None:
        px = _pixels(tex)
        nl = len(me.loops)
        uv = np.empty(nl * 2, dtype=np.float32)
        me.uv_layers.active.data.foreach_get("uv", uv)
        lv = np.empty(nl, dtype=np.int64)
        me.loops.foreach_get("vertex_index", lv)
        col = _sample(px, uv.reshape(-1, 2))
        vcol = np.zeros((nv, 3), dtype=np.float32)
        np.add.at(vcol, lv, col)
        cnt = np.bincount(lv, minlength=nv).astype(np.float32)
        vcol /= np.maximum(cnt, 1)[:, None]
        kinds = _classify_np(_hsv(vcol), reg, hints).argmax(1)
        lum = (0.2126 * vcol[:, 0] + 0.7152 * vcol[:, 1] + 0.0722 * vcol[:, 2]).astype(np.float32)
        low = smooth(lum, 40, same=kinds)
        ref = np.zeros(nv, dtype=np.float32)
        for k in np.unique(kinds):
            sel = kinds == k
            ref[sel] = np.percentile(low[sel], 60)
        strength = np.array([_KIND_DELIGHT[k] for k in KINDS], dtype=np.float32)[kinds] * delight
        g = (ref / np.maximum(low, 0.03)) ** strength
        # Smooth across kind borders too, so the gain never steps at a seam.
        g = smooth(np.clip(g, 0.7, 1.5).astype(np.float32), 10)
        gain = g ** 2.2  # display-space gain to a linear multiplier
        # Palette correction: each named hint's median de-lit colour is pulled to its target colour
        # by a per-channel linear gain (texture variation is kept, only the mean moves).
        if palette:
            hsv_v = _hsv(vcol)
            taken = np.zeros(nv, dtype=np.float32)
            per = []
            for h in reversed(hints):  # later hints win
                m = _soft_range(hsv_v[:, 0], *h["hue"], 6, wrap=True) * _soft_range(hsv_v[:, 1], *h["sat"], 0.04) * _soft_range(hsv_v[:, 2], *h["val"], 0.04)
                m = m * _region_np(reg, h["region"]) * (1 - taken)
                taken = np.maximum(taken, m)
                per.append((h, m))
            for h, m in per:
                tgt = palette.get(h.get("name")) or palette.get(h["kind"])
                sel = m > 0.5
                if tgt is None or sel.sum() < 20:
                    continue
                cur = _srgb_to_lin(np.median(vcol[sel], 0)) * np.median(gain[sel])
                g3 = np.array(_rgb(tgt)) / np.maximum(cur, 1e-3)
                # Target colours are read off a lit image: take its hue and saturation in full but
                # only part of its brightness, which the stage lighting supplies.
                lum = float(g3 @ np.array([0.2126, 0.7152, 0.0722]))
                g3 = np.clip(g3 / max(lum, 1e-3), 0.4, 2.5) * lum**0.5
                h["_gain"] = tuple(float(x) for x in g3)
    for name, data in (("cs_region", reg), ("cs_gain", np.stack([gain] * 3, -1))):
        if name in me.color_attributes:
            me.color_attributes.remove(me.color_attributes[name])
        a = me.color_attributes.new(name, "FLOAT_COLOR", "POINT")
        rgba = np.ones((nv, 4), dtype=np.float32)
        rgba[:, :3] = data
        a.data.foreach_set("color", rgba.ravel())


_KIND_BSDF = {
    "cloth": {"Roughness": 0.78, "Sheen Weight": 0.2, "Sheen Roughness": 0.5, "Specular IOR Level": 0.35},
    "skin": {
        "Roughness": 0.46,
        "Subsurface Weight": 0.25,
        "Subsurface Radius": (1.0, 0.42, 0.25),
        "Subsurface Scale": 0.006,
        "Subsurface Anisotropy": 0.3,
        "Specular IOR Level": 0.38,
        "Coat Weight": 0.06,
        "Coat Roughness": 0.35,
        "Sheen Weight": 0.08,
        "Sheen Roughness": 0.4,
    },
    # Soft, mostly matte hair: no coat (a coat reads as wet plastic), a broad anisotropic highlight.
    "hair": {"Roughness": 0.56, "Anisotropic": 0.45, "Coat Weight": 0.0, "Sheen Weight": 0.15, "Sheen Roughness": 0.5, "Specular IOR Level": 0.32},
    "wool": {"Roughness": 0.92, "Sheen Weight": 0.85, "Sheen Roughness": 0.55, "Specular IOR Level": 0.2},
    "knit": {"Roughness": 0.88, "Sheen Weight": 0.6, "Sheen Roughness": 0.45, "Specular IOR Level": 0.25},
    "leather": {"Roughness": 0.55, "Coat Weight": 0.08, "Coat Roughness": 0.4, "Sheen Weight": 0.22, "Sheen Roughness": 0.5, "Specular IOR Level": 0.45},
}
# De-lighting strength per kind: painted hair highlights carry the hair's form, so keep most of them.
_KIND_DELIGHT = {"cloth": 0.8, "skin": 1.0, "hair": 0.35, "wool": 0.8, "knit": 0.8, "leather": 0.8}
# Bump: (texture high-pass strength, procedural strength)
_KIND_BUMP = {"cloth": (0.25, 0.0), "skin": (0.06, 0.05), "hair": (0.35, 0.45), "wool": (0.35, 0.5), "knit": (0.45, 0.25), "leather": (0.25, 0.1)}


def skin_hair_cloth(objs, hints=None, delight: float = 0.55, palette: dict | None = None) -> None:
    """Replace the character's single baked material with per-kind shading driven by HSV masks.

    `hints` is a list of {'kind': one of KINDS, 'hue': (lo, hi) degrees (wraps when lo > hi),
    'sat': (lo, hi), 'val': (lo, hi), 'region': head|hands|skin|body|legs|any}, later wins,
    or recipe MaterialHints (finish -> kind), or None/'auto' for AUTO_HINTS. `delight` (0-1)
    flattens low-frequency baked lighting within each kind.
    """
    hints = _norm_hints(hints)
    arm = _armature(objs)
    ob = _mesh(objs)
    tex = _texture(ob)
    if tex is None:
        return
    weld(ob)
    _vertex_data(ob, arm, hints, delight, palette)
    for h in hints:
        if "_gain" in h:
            print("charshade: %s colour gain (%.2f, %.2f, %.2f)" % (h.get("name", h["kind"]), *h["_gain"]))
    # Head span (object z) for the hair's root-to-tip variation.
    me = ob.data
    zs = np.empty(len(me.vertices) * 3, dtype=np.float32)
    me.vertices.foreach_get("co", zs)
    zs = zs.reshape(-1, 3)[:, 2]
    head_z = (float(np.percentile(zs, 85)), float(zs.max()))
    mat = bpy.data.materials.new(f"{ob.name}_charshade")
    mat.use_nodes = True
    N = _Nodes(mat)
    out = next(n for n in N.nt.nodes if n.type == "OUTPUT_MATERIAL")
    for n in list(N.nt.nodes):
        if n.name != out.name:
            N.nt.nodes.remove(n)
    uvn = N.new("ShaderNodeUVMap")
    uvn.uv_map = ob.data.uv_layers.active.name
    img = N.new("ShaderNodeTexImage", image=tex, interpolation="Cubic")
    N.link(uvn.outputs["UV"], img.inputs["Vector"])
    src = img.outputs["Color"]
    reg_a = N.new("ShaderNodeVertexColor", layer_name="cs_region")
    gain_a = N.new("ShaderNodeVertexColor", layer_name="cs_gain")
    rsep = N.new("ShaderNodeSeparateColor")
    N.link(reg_a.outputs["Color"], rsep.inputs[0])
    head, hands, legs = rsep.outputs
    regions = {
        "head": head,
        "hands": hands,
        "skin": N.math("ADD", head, hands, clamp=True),
        "body": N.math("MULTIPLY", N.math("SUBTRACT", 1.0, N.math("ADD", head, hands, clamp=True), clamp=True), N.math("SUBTRACT", 1.0, legs)),
        "legs": legs,
        "any": 1.0,
    }
    # HSV judged as seen (display space), like kit._apply_finishes.
    gam = N.new("ShaderNodeGamma")
    gam.inputs["Gamma"].default_value = 1 / 2.2
    N.link(src, gam.inputs["Color"])
    hsv = N.new("ShaderNodeSeparateColor", mode="HSV")
    N.link(gam.outputs["Color"], hsv.inputs[0])
    Hh, Ss, Vv = hsv.outputs

    def soft(sock, lo, hi, w):
        a = N.math("MULTIPLY", N.math("ADD", N.math("SUBTRACT", sock, lo), w), 1 / w, clamp=True)
        b = N.math("MULTIPLY", N.math("ADD", N.math("SUBTRACT", hi, sock), w), 1 / w, clamp=True)
        return N.math("MULTIPLY", a, b)

    weights: dict[str, object] = {k: 0.0 for k in KINDS}
    weights["cloth"] = 1.0
    hint_masks = []
    for h in hints:
        lo, hi = h["hue"][0] / 360, h["hue"][1] / 360
        if h["hue"] == (0, 360) or (h["hue"][1] - h["hue"][0]) >= 360:
            hm = 1.0
        elif lo > hi:
            hm = N.math("MAXIMUM", soft(Hh, lo, 1.1, 6 / 360), soft(Hh, -0.1, hi, 6 / 360))
        else:
            hm = soft(Hh, lo, hi, 6 / 360)
        m = N.math("MULTIPLY", soft(Ss, *h["sat"], 0.04), soft(Vv, *h["val"], 0.04))
        if hm != 1.0:
            m = N.math("MULTIPLY", m, hm)
        r = regions[h["region"]]
        if r != 1.0:
            m = N.math("MULTIPLY", m, r)
        keep = N.math("SUBTRACT", 1.0, m)
        for k in KINDS:
            if weights[k] != 0.0:
                weights[k] = N.math("MULTIPLY", weights[k], keep)
        weights[h["kind"]] = m if weights[h["kind"]] == 0.0 else N.math("ADD", weights[h["kind"]], m)
        hint_masks.append((h, m))
    # De-lit base colour; socket walls (if real_eyes carved any) become a soft lid shadow.
    base = N.mix(1.0, src, gain_a.outputs["Color"], blend="MULTIPLY")
    delit = base
    for h, m in hint_masks:
        if "_gain" in h:
            # From the de-lit colour, not the running result, so overlapping ranges never compound.
            base = N.mix(m, base, N.mix(1.0, delit, (*h["_gain"], 1.0), blend="MULTIPLY"))
    if "cs_socket" in ob.data.color_attributes:
        sock = N.new("ShaderNodeVertexColor", layer_name="cs_socket")
        sw = N.new("ShaderNodeSeparateColor")
        N.link(sock.outputs["Color"], sw.inputs[0])
        lid = N.mix(1.0, base, (0.30, 0.16, 0.13, 1.0), blend="MULTIPLY")
        base = N.mix(N.smooth(sw.outputs[0], 0.0, 0.6), base, lid)
        # The upper-lid band real_eyes laid over the iris top is a lash line.
        base = N.mix(N.math("MULTIPLY", N.smooth(sw.outputs[0], 0.7, 0.85), 0.85), base, (0.02, 0.01, 0.006, 1.0))
    lum = N.new("ShaderNodeRGBToBW")
    N.link(src, lum.inputs[0])
    tc = N.new("ShaderNodeTexCoord")
    # Hair strands: noise stretched along z (the bob hangs down), plus a radial tangent for anisotropy.
    strand_map = N.new("ShaderNodeMapping")
    strand_map.inputs["Scale"].default_value = (420.0, 420.0, 18.0)
    N.link(tc.outputs["Object"], strand_map.inputs["Vector"])
    strands = N.new("ShaderNodeTexNoise")
    strands.inputs["Scale"].default_value = 1.0
    strands.inputs["Detail"].default_value = 4.0
    N.link(strand_map.outputs[0], strands.inputs["Vector"])
    fuzz = N.new("ShaderNodeTexNoise")
    fuzz.inputs["Scale"].default_value = 450.0
    fuzz.inputs["Detail"].default_value = 2.0
    N.link(tc.outputs["Object"], fuzz.inputs["Vector"])
    pores = N.new("ShaderNodeTexVoronoi")
    pores.inputs["Scale"].default_value = 1500.0
    N.link(tc.outputs["Object"], pores.inputs["Vector"])
    proc = {"hair": strands.outputs["Fac"], "wool": fuzz.outputs["Fac"], "knit": fuzz.outputs["Fac"], "skin": pores.outputs["Distance"], "leather": fuzz.outputs["Fac"], "cloth": None}
    tang = N.new("ShaderNodeTangent", direction_type="RADIAL", axis="Z")
    geo = N.new("ShaderNodeNewGeometry")
    strand_dir = N.vmath("NORMALIZE", N.vmath("CROSS_PRODUCT", geo.outputs["Normal"], tang.outputs["Tangent"]))
    # One Principled BSDF whose inputs are blended per kind (several BSDFs would overflow
    # Cycles' closure budget): weights normalised, remainder plain cloth.
    present = [k for k in KINDS if weights[k] != 0.0]
    total = None
    for k in present:
        total = weights[k] if total is None else N.math("ADD", total, weights[k])
    wn = {k: N.math("DIVIDE", weights[k], N.math("MAXIMUM", total, 1e-4)) for k in present}

    def blend(get):
        acc = None
        for k in present:
            v = get(k)
            if v is None:
                continue
            term = N.math("MULTIPLY", wn[k], v)
            acc = term if acc is None else N.math("ADD", acc, term)
        return acc if acc is not None else 0.0

    keys = sorted({key for k in present for key, v in _KIND_BSDF[k].items() if not isinstance(v, tuple)})
    vals = {}
    for key in keys:
        dflt = {"Roughness": 0.7, "Specular IOR Level": 0.5}.get(key, 0.0)
        vals[key] = blend(lambda k, key=key: _KIND_BSDF[k].get(key, dflt))
    hgt = blend(lambda k: _KIND_BUMP[k][0])
    hgt = N.math("MULTIPLY", lum.outputs[0], hgt)
    for k in present:
        if proc[k] is not None and _KIND_BUMP[k][1]:
            hgt = N.math("ADD", hgt, N.math("MULTIPLY", proc[k], N.math("MULTIPLY", wn[k], _KIND_BUMP[k][1] * 0.5)))
    bump = N.new("ShaderNodeBump")
    bump.inputs["Distance"].default_value = 0.0008
    bump.inputs["Strength"].default_value = 1.0
    N.link(hgt, bump.inputs["Height"])
    if "hair" in wn:
        # Darker roots near the crown, lighter tips, and strand-to-strand value variation.
        zsep = N.new("ShaderNodeSeparateXYZ")
        N.link(tc.outputs["Object"], zsep.inputs[0])
        rt = N.new("ShaderNodeMapRange")
        N.link(zsep.outputs["Z"], rt.inputs["Value"])
        rt.inputs["From Min"].default_value = head_z[0]
        rt.inputs["From Max"].default_value = head_z[1]
        rt.inputs["To Min"].default_value = 1.15
        rt.inputs["To Max"].default_value = 0.8
        var = N.math("MULTIPLY", rt.outputs["Result"], N.math("ADD", 0.88, N.math("MULTIPLY", strands.outputs["Fac"], 0.24)))
        tinted = N.mix(1.0, base, N.new("ShaderNodeCombineColor").outputs[0], blend="MULTIPLY")
        cc = tinted.node.inputs
        comb = next(i for i in cc if i.name == "B" and i.type == "RGBA").links[0].from_node
        for k in range(3):
            N.link(var, comb.inputs[k])
        base = N.mix(wn["hair"], base, tinted)
    skin_w = wn.get("skin", 0.0)
    hs = N.new("ShaderNodeHueSaturation")
    hs.inputs["Saturation"].default_value = 1.08
    N.link(base, hs.inputs["Color"])
    bc = N.mix(skin_w, base, hs.outputs["Color"])
    sk = _KIND_BSDF["skin"]
    b = N.bsdf(**{"Base Color": bc, "Normal": bump.outputs["Normal"], "Tangent": strand_dir, "Subsurface Radius": sk["Subsurface Radius"], "Subsurface Scale": sk["Subsurface Scale"], **vals})
    shader = b.outputs[0]
    N.link(shader, out.inputs["Surface"])
    ob.data.materials.clear()
    ob.data.materials.append(mat)


# ------------------------------------------------------------------ prepare hook


def _scale_mask(mask: np.ndarray, centre: tuple[int, int], k: float) -> np.ndarray:
    """The mask scaled by k about pixel centre (i, j), nearest neighbour."""
    h, w = mask.shape
    i, j = centre
    yy, xx = np.mgrid[0:h, 0:w]
    sy = np.clip(np.round(j + (yy - j) / k).astype(int), 0, h - 1)
    sx = np.clip(np.round(i + (xx - i) / k).astype(int), 0, w - 1)
    return mask[sy, sx]


def scale_eyes(found: dict, k: float) -> dict:
    """Bigger (k > 1) or smaller located eyes: eyeball radius and the carved opening and lid scale
    about each pupil, the centre moves back so the ball keeps its depth in the face."""
    if k == 1.0:
        return found
    out = dict(found)
    r0 = found["radius"]
    out["radius"] = r0 * k
    for side in ("left", "right"):
        c = Vector(found[side])
        out[side] = tuple(c + Vector((0, 0.85 * r0 * (k - 1), 0)))
    if "_front" in found:
        img, pos, hit, masks, frame = found["_front"]
        m2 = dict(masks)
        for side in ("left", "right"):
            px = found[f"{side}_pixel"]
            m2[side] = _scale_mask(masks[side], px, k)
            m2[f"{side}_lid"] = _scale_mask(masks[f"{side}_lid"], px, k)
        out["_front"] = (img, pos, hit, m2, frame)
    return out


def prepare(objs, eyes="auto", hints=None, delight: float = 0.55, debug_dir: Path | None = None, log=print, palette: dict | None = None, eye_scale: float = 1.0):
    """Look-dev prepare hook: shade skin/hair/cloth, then add real eyes.

    `eyes` is 'auto' (locate them), None (no eyes), or a dict override with `left`, `right`,
    `radius` and optionally `iris_color`, `iris_frac`, `pupil_frac`, `look`.
    """
    new = []
    spec = None
    if eyes is not None:
        spec = dict(eyes) if isinstance(eyes, dict) else {}
        if not {"left", "right", "radius"} <= set(spec):
            try:
                found = locate_eyes(objs, debug_path=(debug_dir / "eye_locator.png") if debug_dir else None)
            except RuntimeError as e:
                # No confident pair: keep the painted eyes rather than put an eyeball somewhere wrong.
                log(f"{e}; keeping the painted eyes (pass an eyes override to place them)")
                spec = None
            else:
                log(
                    "charshade: eyes at left=(%.4f, %.4f, %.4f) right=(%.4f, %.4f, %.4f) radius=%.4f iris_frac=%.2f iris_color=#%02x%02x%02x"
                    % (*found["left"], *found["right"], found["radius"], found["iris_frac"], *(int(255 * c) for c in found["iris_color"]))
                )
                if {"left", "right"} & set(spec):
                    found.pop("_front", None)  # the located masks belong to the located centres
                spec = {**scale_eyes(found, eye_scale), **spec}
    if spec is not None:
        new = real_eyes(
            objs,
            spec["left"],
            spec["right"],
            spec["radius"],
            spec.get("iris_color", "#5a3a22"),
            spec.get("look", (0, -1, 0)),
            iris_frac=spec.get("iris_frac", 0.55),
            pupil_frac=spec.get("pupil_frac", 0.4),
            _front=spec.get("_front"),
        )
    if hints is not False:
        skin_hair_cloth(objs, hints, delight, palette)
    return list(objs) + new


# Every tunable of the kit, as one per-candidate settings dict (plain data, recipe-ready):
#   mode       none | auto | eyes | skin
#   eyes       None (locate) or overrides: left, right, radius, iris_color, iris_frac, pupil_frac, look
#   eye_scale  eyeball and opening scale about each located pupil
#   palette    {hint name or kind: target hex}, colours read off the 2D target
#   hints      None (AUTO_HINTS) or a list of hint dicts
#   delight    0-1 de-lighting strength
SETTINGS_DEFAULTS: dict = {"mode": "auto", "eyes": None, "eye_scale": 1.0, "palette": None, "hints": None, "delight": 0.55}


def settings(**over) -> dict:
    """SETTINGS_DEFAULTS with overrides; unknown keys are an error."""
    bad = set(over) - set(SETTINGS_DEFAULTS)
    if bad:
        raise ValueError(f"charshade: unknown settings {sorted(bad)}; known {sorted(SETTINGS_DEFAULTS)}")
    return {**SETTINGS_DEFAULTS, **over}


def preparer(
    mode: str = "auto", eyes=None, hints=None, debug_dir: Path | None = None, palette: dict | None = None, eye_scale: float = 1.0, delight: float = 0.55, settings_: dict | None = None
):
    """A `prepare(objs)` closure for lookdev.render: mode auto (eyes and shading), eyes, skin, or none.

    Pass either the keywords or one `settings_` dict (see SETTINGS_DEFAULTS), which wins.
    """
    if settings_ is not None:
        cfg = settings(**settings_)
        mode, eyes, hints, palette, eye_scale, delight = cfg["mode"], cfg["eyes"], cfg["hints"], cfg["palette"], cfg["eye_scale"], cfg["delight"]
    if mode in (None, "none"):
        return None
    e = eyes if eyes is not None else "auto"

    def _prep(objs):
        return prepare(
            objs,
            eyes=e if mode in ("auto", "eyes") else None,
            hints=(hints if mode in ("auto", "skin") else False),
            delight=delight,
            debug_dir=debug_dir,
            palette=palette,
            eye_scale=eye_scale,
        )

    return _prep
