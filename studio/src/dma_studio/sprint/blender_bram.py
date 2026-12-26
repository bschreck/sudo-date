"""Assemble Bram's part-based beauty candidates: pinned rigged body (slimmed from B2) cut inside the scarf
with the cowl pulled onto the new neck, the generated head (B1: the neutral head with a closed-mouth smile
baked in; B2: the target's own grin from a single view; B3: the relaxed closed mouth from a single view, its
lips cut apart over teeth, gums and tongue of their own, 5:4:15b), healed texture seams, strand hair, brows, lashes
and beard, shared kit with lid-true carved eyes, then the coat and vest finishes.

Implements 5:4:7i, 5:4:15h (the approach of 5:4:7e; shading from the kit of 5:4:7d; settings as recipe variants,
5:4:7d). Free (bpy only); the result is a self-contained .blend (textures packed) at
`.cache/candidates/bram_B/<name>.blend` with its build record `<name>.json` beside it and a
content-addressed copy under the `assemble` stage. Generic helpers come from `blender_parts`.
"""

from __future__ import annotations

import colorsys
import math
from pathlib import Path

import numpy as np

from .. import cache
from ..recipe import Recipe
from . import blender_parts as bp

import bpy  # noqa: E402
import bmesh  # noqa: E402
from mathutils import Matrix, Vector  # noqa: E402
from mathutils.bvhtree import BVHTree  # noqa: E402

VERSION = 2  # in the assemble key with the recipe settings (bram_B2 was built at 2)
GROOM_VERSION = 9  # B2: groom settings from the recipe (tousle, top reach, root push)
# Pinned Meshy body (world metres, 1.80 m, facing -y): the old head's chin is at about 1.50 and the
# chunky cowl scarf rises to about 1.60 at the sides and back.
CUT_LOW, CUT_HIGH = 1.44, 1.615  # between these, skin/hair faces and the neck core go; above HIGH all
NECK_AXIS = (0.0, -0.01)
NECK_CORE_R = 0.072
CHIN_Z = 1.485
HEAD_H = 0.248  # chin to crown of the bald head (adult man, about 7.5 heads at 1.80 m)
STUB_Z = 1.425  # the head's neck stub ends inside the scarf
HEAD_Y = 0.0  # extra shift (m) of the head along y from its neck-axis placement (-: forward; B3, 5:4:15h)
SMILE = 1.5  # strength of the warm closed-mouth smile baked into the sculpt (Track 1, beauty)
# The bald neutral front (face_v1, fractions of the 2048 image): crown, chin, iris centres, midline,
# eye opening width, the closed lip line and the mouth corners.
IMG = {"crown": 0.075, "chin": 0.79, "right_eye": (0.386, 0.388), "left_eye": (0.613, 0.386), "mid_x": 0.4995,
       "open_w": 0.093, "lip_y": 0.628, "mouth_x": (0.405, 0.597)}
# brow boxes of the front image (x ranges per brow, y range)
BROW_X = ((0.29, 0.468), (0.532, 0.71))
BROW_Y = (0.282, 0.362)
EYES = {"iris_frac": 0.58}  # iris colour: sampled from the target's pixels (bram.palette()["iris"])


IRIS = ["#000000"]  # set by assemble from the sampled palette
EYE_SIZE = [1.0]  # eyeball radius factor (set by configure)
EYE_DEPTH = [0.8]  # the eyeball's centre this many radii behind the sculpt's eye surface (set by configure)


def _scale() -> float:
    return HEAD_H / (IMG["chin"] - IMG["crown"])


# ------------------------------------------------------------------ body


def _skin_or_hair(rgb, z: float) -> bool:
    h, s, v = colorsys.rgb_to_hsv(*rgb)
    h *= 360
    skin = (h <= 28 or h >= 350) and 0.4 <= s <= 0.75 and v >= 0.5
    hair = v < 0.34 and z > 1.565
    return skin or hair


def _old_head(c: Vector) -> bool:
    """The old neck core, by position (an elliptic core about the neck axis)."""
    x, y = c.x - NECK_AXIS[0], c.y - NECK_AXIS[1]
    return (x / NECK_CORE_R) ** 2 + (y / (NECK_CORE_R * 1.3)) ** 2 < 1


def _old_face_zone(c: Vector) -> bool:
    """In front of the core: the old face and chin (cut only where the texture is skin or hair, so the
    scarf's own front roll keeps its top)."""
    return c.z > 1.475 and c.y - NECK_AXIS[1] < -0.02 and abs(c.x - NECK_AXIS[0]) < 0.1


def body(glb: Path):
    """The pinned rigged body with the old head, neck and hair removed (the cowl scarf stays)."""
    objs = bp._import(glb)
    arm = next(o for o in objs if o.type == "ARMATURE")
    for o in [o for o in objs if o.type == "MESH" and len(o.data.vertices) < 600]:
        bpy.data.objects.remove(o, do_unlink=True)
    me = max([o for o in bpy.data.objects if o.type == "MESH"], key=lambda o: len(o.data.vertices))
    me.name = "body"
    img = next(n.image for m in me.data.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image)
    px = bp._img_px(img)
    H, W, _ = px.shape
    mw = me.matrix_world
    bm = bmesh.new()
    bm.from_mesh(me.data)
    bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=1e-5)  # glTF splits seams; weld so islands are real
    uv = bm.loops.layers.uv.active
    kill = []
    for f in bm.faces:
        c = mw @ f.calc_center_median()
        if c.z < CUT_LOW:
            continue
        if c.z > CUT_HIGH or _old_head(c):
            kill.append(f)
            continue
        if math.hypot(c.x - NECK_AXIS[0], c.y - NECK_AXIS[1]) > 0.12 and not _old_face_zone(c):
            continue
        u = sum(l[uv].uv.x for l in f.loops) / len(f.loops)
        v = sum(l[uv].uv.y for l in f.loops) / len(f.loops)
        rgb = px[min(H - 1, int((v % 1) * H)), min(W - 1, int((u % 1) * W))]
        if _skin_or_hair(tuple(float(x) for x in rgb), c.z):
            kill.append(f)
    bmesh.ops.delete(bm, geom=kill, context="FACES")
    # sawtooth along the cut: faces hanging on by one edge (two or more open edges) go, a few passes
    for _ in range(4):
        tooth = [f for f in bm.faces if (mw @ f.calc_center_median()).z > CUT_LOW and sum(e.is_boundary for e in f.edges) >= 2]
        if not tooth:
            break
        bmesh.ops.delete(bm, geom=tooth, context="FACES")
    # small islands left floating where the cut passed (shreds of the old head)
    seen, drop = set(), []
    for f in bm.faces:
        if f in seen:
            continue
        isl, stack = [], [f]
        seen.add(f)
        while stack:
            g = stack.pop()
            isl.append(g)
            for e in g.edges:
                for h in e.link_faces:
                    if h not in seen:
                        seen.add(h)
                        stack.append(h)
        if len(isl) < 150:
            drop += isl
    bmesh.ops.delete(bm, geom=drop, context="FACES")
    bmesh.ops.delete(bm, geom=[v for v in bm.verts if not v.link_faces], context="VERTS")
    bm.to_mesh(me.data)
    bm.free()
    return arm, me


# ------------------------------------------------------------------ head


def head(glb: Path):
    """The generated head: chin-to-crown HEAD_H, chin at CHIN_Z, neck stub ending inside the scarf."""
    objs = bp._import(glb)
    meshes = [o for o in objs if o.type == "MESH"]
    bpy.ops.object.select_all(action="DESELECT")
    for o in meshes:
        o.select_set(True)
    bpy.context.view_layer.objects.active = meshes[0]
    if len(meshes) > 1:
        bpy.ops.object.join()
    hd = bpy.context.view_layer.objects.active
    hd.name = "head"
    bpy.ops.object.parent_clear(type="CLEAR_KEEP_TRANSFORM")
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
    for o in objs:
        if o.name in bpy.data.objects and o.type == "EMPTY":
            bpy.data.objects.remove(o, do_unlink=True)
    co = bp._world_co(hd)
    if IMG.get("stretch"):  # the mesh came out taller than its front image: squash it back about its crown (5:4:15h)
        top = co[:, 2].max()
        hd.data.transform(Matrix.Translation((0, 0, top)) @ Matrix.Diagonal((1, 1, 1 / IMG["stretch"], 1)) @ Matrix.Translation((0, 0, -top)))
        co = bp._world_co(hd)
    lo, hi = co.min(0), co.max(0)
    total = hi[2] - lo[2]
    # the mesh spans the crown to the bottom of the (padded) image, or to the row `foot` (5:4:15h)
    span = (IMG.get("foot") or 1.0) - IMG["crown"]
    m_chin = hi[2] - total * (IMG["chin"] - IMG["crown"]) / span
    s = HEAD_H / (hi[2] - m_chin)
    hh = hi[2] - m_chin
    band = co[(co[:, 2] < m_chin - 0.05 * hh) & (co[:, 2] > m_chin - 0.2 * hh)]
    nc = band.mean(0) if len(band) else co.mean(0)
    me = hd.data
    me.transform(Matrix.Translation(Vector((-nc[0], -nc[1], -m_chin))))
    me.transform(Matrix.Scale(s, 4))
    hd.location = (NECK_AXIS[0], NECK_AXIS[1] + 0.012 + HEAD_Y, CHIN_Z)
    bpy.context.view_layer.update()
    co = bp._world_co(hd)
    bm = bmesh.new()
    bm.from_mesh(me)
    bm.verts.ensure_lookup_table()
    bmesh.ops.delete(bm, geom=[bm.verts[i] for i in np.nonzero(co[:, 2] < STUB_Z)[0]], context="VERTS")
    bm.to_mesh(me)
    bm.free()
    for p in me.polygons:
        p.use_smooth = True
    hd["chin_z"] = CHIN_Z
    return hd


def _bvh(ob) -> BVHTree:
    me = ob.data
    me.calc_loop_triangles()
    mw = ob.matrix_world
    return BVHTree.FromPolygons([mw @ v.co for v in me.vertices], [tuple(t.vertices) for t in me.loop_triangles])


def _img_to_world(hd, fx: float, fy: float) -> tuple[float, float]:
    s = _scale()
    return hd.location.x + (fx - IMG["mid_x"]) * s, CHIN_Z + (IMG["chin"] - fy) * s


def eye_spec(hd) -> dict:
    bvh = _bvh(hd)
    s = _scale()
    radius = 0.5 * IMG["open_w"] * s * 0.98 * EYE_SIZE[0]
    out = dict(EYES)
    out["radius"] = radius
    out["iris_color"] = IRIS[0]
    for side in ("left", "right"):
        x, z = _img_to_world(hd, *IMG[f"{side}_eye"])
        loc, *_ = bvh.ray_cast(Vector((x, -1.0, z)), Vector((0, 1, 0)))
        out[side] = (x, (loc.y if loc is not None else -0.1) + radius * EYE_DEPTH[0], z)
    print(f"eyes: {out}")
    return out


# ------------------------------------------------------------------ mouth: lip seam + interior


def _inside(poly: np.ndarray, pts: np.ndarray) -> np.ndarray:
    """Even-odd point-in-polygon for many points."""
    out = np.zeros(len(pts), bool)
    x, y = pts[:, 0], pts[:, 1]
    for (ax, ay), (bx, by) in zip(poly, np.roll(poly, -1, 0)):
        cross = ((ay > y) != (by > y)) & (x < (bx - ax) * (y - ay) / ((by - ay) or 1e-12) + ax)
        out ^= cross
    return out


def _eye_polys(lid: list, lid_low: list, P: dict | None = None) -> dict:
    """Per side: the measured opening (front image fractions), the opening to carve and its upper lid line.
    P (`eye_open`) narrows the carved opening about the iris centre: `width`, `height` (the upper lid lowered
    toward the centre) and `lower` (the lower lid raised: the smile squint)."""
    P = P or {}
    w, h, lo_k = P.get("width", 1.0), P.get("height", 1.0), P.get("lower", 1.0)
    up, lo = np.array(lid, float)[:, :2], np.array(lid_low, float)[:, :2]
    out = {}
    for side, mirror in (("right", False), ("left", True)):
        u, l = up.copy(), lo.copy()
        if mirror:
            u[:, 0], l[:, 0] = 2 * IMG["mid_x"] - u[:, 0], 2 * IMG["mid_x"] - l[:, 0]
        cx, cy = IMG[f"{side}_eye"]
        u2, l2 = u.copy(), l.copy()
        u2[:, 0], l2[:, 0] = cx + (u[:, 0] - cx) * w, cx + (l[:, 0] - cx) * w
        u2[:, 1], l2[:, 1] = cy + (u[:, 1] - cy) * h, cy + (l[:, 1] - cy) * lo_k
        out[side] = (np.concatenate([u, l[::-1]]), np.concatenate([u2, l2[::-1]]), u2)
    return out


def eye_masks(hd, lid: list, lid_low: list, P: dict | None = None, res: int = 512, half: float = 0.09):
    """The kit's `_front` carve masks from the eye openings measured on the front image (his right eye's upper
    and lower lid lines, outer corner first; mirrored for the left): `left`/`right` the openings, and a thin
    band along each upper lid (`*_lid`) the kit lays on the ball as a lash line. World frame about the eyes."""
    s = _scale()
    zc = CHIN_Z + (IMG["chin"] - 0.5 * (IMG["right_eye"][1] + IMG["left_eye"][1])) * s
    x0, x1, z0, z1 = hd.location.x - half, hd.location.x + half, zc - half, zc + half
    xs = x0 + (np.arange(res) + 0.5) / res * (x1 - x0)
    zs = z1 - (np.arange(res) + 0.5) / res * (z1 - z0)
    X, Z = np.meshgrid(xs, zs)
    fx = IMG["mid_x"] + (X - hd.location.x) / s  # world -> front image fractions
    fy = IMG["chin"] - (Z - CHIN_Z) / s
    pts = np.stack([fx.ravel(), fy.ravel()], 1)
    masks = {}
    for side, (_, poly, u) in _eye_polys(lid, lid_low, P).items():
        masks[side] = _inside(poly, pts).reshape(res, res)
        band = np.concatenate([u + [0, -0.004], u[::-1] + [0, 0.0005]])
        masks[f"{side}_lid"] = _inside(band, pts).reshape(res, res)
    print(f"eye masks: opening {int(masks['right'].sum())} + {int(masks['left'].sum())} px of {res}x{res}")
    return (None, None, None, masks, (x0, x1, z0, z1))


def lid_paint(hd, lid: list, lid_low: list, P: dict) -> None:
    """Where a narrowed opening (P) leaves the painted eye outside it, the lids are skin: those vertices take the
    texture's own lid skin (the median just above the upper lid line), blended in through a colour attribute
    (alpha = mask, soft at the edge) ahead of the base colour."""
    co = bp._world_co(hd)
    s = _scale()
    fx = IMG["mid_x"] + (co[:, 0] - hd.location.x) / s
    fy = IMG["chin"] - (co[:, 2] - CHIN_Z) / s
    pts = np.stack([fx, fy], 1)
    front = co[:, 1] < np.median(co[:, 1])
    rgb = _tex_rgb(hd)[:, :3]
    paint = np.zeros((len(co), 4), np.float32)
    for side, (old, new, u) in _eye_polys(lid, lid_low, P).items():
        above = np.concatenate([u + [0, -0.02], u[::-1] + [0, -0.008]])
        ref = _inside(above, pts) & front
        if ref.sum() < 5:
            continue
        c = np.median(rgb[ref], 0)
        lin = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)
        grow = old.copy()
        cxy = grow.mean(0)
        grow = cxy + (grow - cxy) * 1.08  # a little past the painted opening (its dark outline)
        sel = _inside(grow, pts) & ~_inside(new, pts) & front
        paint[sel, :3] = lin
        paint[sel, 3] = 1.0
    me = hd.data
    attr = me.color_attributes.new("lid_paint", "FLOAT_COLOR", "POINT")
    attr.data.foreach_set("color", paint.ravel())
    for m in me.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        vc = nt.nodes.new("ShaderNodeVertexColor")
        vc.layer_name = "lid_paint"
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        nt.links.new(vc.outputs["Alpha"], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        nt.links.new(vc.outputs["Color"], mix.inputs["B"])
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
    print(f"lids painted: {int((paint[:, 3] > 0).sum())} vertices")


def _dark_material(name: str, rgb, rough: float = 0.6, sss: float = 0.0) -> bpy.types.Material:
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    b.inputs["Base Color"].default_value = (*rgb, 1)
    b.inputs["Roughness"].default_value = rough
    if sss:
        b.inputs["Subsurface Weight"].default_value = sss
        b.inputs["Subsurface Radius"].default_value = (1.0, 0.3, 0.2)
        b.inputs["Subsurface Scale"].default_value = 0.004
    return m


def mouth_frame(hd) -> dict:
    """The closed mouth's frame from the front image: centre x, half width, lip-line z, surface y."""
    return lip_seam(hd, cut=False)


def lip_seam(hd, cut: bool = True) -> dict:
    """Split the closed lips along the lip line between the mouth corners (the corners stay joined), so
    face shape keys can part them; returns the mouth frame (centre, half width, lip-line z, surface y)."""
    bvh = _bvh(hd)
    x0, z = _img_to_world(hd, IMG["mouth_x"][0], IMG["lip_y"])
    x1, _ = _img_to_world(hd, IMG["mouth_x"][1], IMG["lip_y"])
    xc = (x0 + x1) / 2
    hw = (x1 - x0) / 2
    # refine the line height: the darkest texture row near the estimate at the mouth centre
    loc, *_ = bvh.ray_cast(Vector((xc, -1.0, z)), Vector((0, 1, 0)))
    y_front = loc.y if loc is not None else -0.1
    if not cut:
        return {"xc": xc, "hw": hw, "z": z, "y": y_front}
    mw = hd.matrix_world
    inv = mw.inverted()
    bm = bmesh.new()
    bm.from_mesh(hd.data)
    # faces of the lip region: inside the corners, near the line, on the front surface
    reg = [f for f in bm.faces
           if abs((mw @ f.calc_center_median()).x - xc) < hw * 0.97
           and abs((mw @ f.calc_center_median()).z - z) < 0.006
           and (mw @ f.calc_center_median()).y < y_front + 0.02
           and (mw.to_3x3() @ f.normal).y < 0.2]
    geom = list({v for f in reg for v in f.verts}) + list({e for f in reg for e in f.edges}) + reg
    res = bmesh.ops.bisect_plane(bm, geom=geom, plane_co=inv @ Vector((0, 0, z)), plane_no=(inv.to_3x3() @ Vector((0, 0, 1))).normalized(), dist=1e-5)
    cut = [e for e in res["geom_cut"] if isinstance(e, bmesh.types.BMEdge)]
    inner = [e for e in cut if all(abs((mw @ v.co).x - xc) < hw * 0.93 for v in e.verts)]
    if inner:
        bmesh.ops.split_edges(bm, edges=inner)
    bm.to_mesh(hd.data)
    bm.free()
    print(f"lip seam: {len(inner)} edges split at z={z:.4f}")
    return {"xc": xc, "hw": hw, "z": z, "y": y_front}


def _ellipsoid(name: str, c, r, mat, segs=(24, 12)) -> bpy.types.Object:
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=segs[0], v_segments=segs[1], radius=1.0)
    bmesh.ops.scale(bm, vec=Vector(r), verts=bm.verts)
    bmesh.ops.translate(bm, vec=Vector(c), verts=bm.verts)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    for p in me.polygons:
        p.use_smooth = True
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    me.materials.append(mat)
    return ob


def _teeth_row(name: str, xc, z, y_front, hw, upper: bool, mat) -> bpy.types.Object:
    """A row of rounded teeth on an arch behind the lips."""
    bm = bmesh.new()
    n = 12
    arch_r = hw * 1.05
    for i in range(n):
        a = math.radians(-70 + 140 * (i + 0.5) / n)
        w = 0.0042 if abs(i - (n - 1) / 2) < 1.5 else (0.0038 if abs(i - (n - 1) / 2) < 3.5 else 0.0046)
        h = (0.0095 if upper else 0.0080) * (1.0 if abs(i - (n - 1) / 2) < 2.5 else 0.85)
        cx = xc + math.sin(a) * arch_r
        cy = y_front + 0.0055 + (1 - math.cos(a)) * arch_r * 1.15
        cz = z + (h / 2 + 0.0004 if upper else -h / 2 - 0.0004)
        t = bmesh.ops.create_cube(bm, size=1.0)["verts"]
        bmesh.ops.scale(bm, vec=Vector((w * 0.92, 0.0055, h)), verts=t)
        bmesh.ops.rotate(bm, cent=Vector((0, 0, 0)), matrix=Matrix.Rotation(-a, 3, "Z"), verts=t)
        bmesh.ops.translate(bm, vec=Vector((cx, cy, cz)), verts=t)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    me.materials.append(mat)
    sub = ob.modifiers.new("round", "SUBSURF")
    sub.levels = sub.render_levels = 2
    bev = ob.modifiers.new("bevel", "BEVEL")
    bev.width = 0.0008
    bev.segments = 2
    ob.modifiers.move(1, 0)
    return ob


def _gum_ridge(name: str, xc, z, y_front, hw, upper: bool, mat) -> bpy.types.Object:
    """The gum along a teeth row's arch (the arch of `_teeth_row`): a chain of flattened ellipsoids hugging
    the roots, above the upper teeth and below the lower ones, a little behind their front faces."""
    bm = bmesh.new()
    n = 14
    arch_r = hw * 1.05
    h = 0.0095 if upper else 0.0080
    for i in range(n):
        a = math.radians(-74 + 148 * (i + 0.5) / n)
        cx = xc + math.sin(a) * arch_r
        cy = y_front + 0.0062 + (1 - math.cos(a)) * arch_r * 1.15
        cz = z + (h + 0.0018 if upper else -h - 0.0018)
        g = bmesh.ops.create_uvsphere(bm, u_segments=12, v_segments=8, radius=1.0)["verts"]
        bmesh.ops.scale(bm, vec=Vector((0.0042, 0.0042, 0.0034)), verts=g)
        bmesh.ops.rotate(bm, cent=Vector((0, 0, 0)), matrix=Matrix.Rotation(-a, 3, "Z"), verts=g)
        bmesh.ops.translate(bm, vec=Vector((cx, cy, cz)), verts=g)
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    for p in me.polygons:
        p.use_smooth = True
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    me.materials.append(mat)
    return ob


def _behind_skin(hd, objs, margin: float = 0.0015) -> int:
    """Push every vertex of `objs` that lies in front of (or within `margin` of) the head's skin, seen straight
    from the front, back behind it, so nothing inside the mouth shows through closed lips or cheeks."""
    bvh = _bvh(hd)
    moved = 0
    for o in objs:
        mw, inv = o.matrix_world, o.matrix_world.inverted()
        for v in o.data.vertices:
            w = mw @ v.co
            loc, *_ = bvh.ray_cast(Vector((w.x, -1.0, w.z)), Vector((0, 1, 0)))
            if loc is not None and w.y < loc.y + margin:
                v.co = inv @ Vector((w.x, loc.y + margin, w.z))
                moved += 1
    return moved


def mouth_interior(m: dict, hd=None, lip: float = 0.007) -> list[bpy.types.Object]:
    """Dark cavity, upper and lower teeth, their gums and a tongue at rest, behind the closed lips, each its
    own object (5:4:15b): the teeth's fronts `lip` (m) behind the lip line's surface, and, given the head,
    every part pushed behind its skin."""
    xc, z, y, hw = m["xc"], m["z"], m["y"] + lip, m["hw"]
    cav_m = _dark_material("mouth_cavity", (0.035, 0.012, 0.012), 0.7)
    gum_m = _dark_material("mouth_tongue", (0.42, 0.13, 0.12), 0.35, sss=0.4)
    tooth_m = _dark_material("mouth_teeth", (0.78, 0.74, 0.66), 0.25, sss=0.2)
    cav = _ellipsoid("mouth_cavity", (xc, y + 0.026, z - 0.004), (hw * 0.95, 0.026, 0.016), cav_m)
    for p in cav.data.polygons:  # seen from inside: flip so the dark walls face in
        p.flip()
    up = _teeth_row("teeth_upper", xc, z, y, hw * 0.78, True, tooth_m)
    lo = _teeth_row("teeth_lower", xc, z - 0.0005, y + 0.0015, hw * 0.72, False, tooth_m)
    tg = _ellipsoid("tongue", (xc, y + 0.026, z - 0.011), (hw * 0.62, 0.022, 0.007), gum_m)
    gums_m = _dark_material("mouth_gums", (0.55, 0.2, 0.19), 0.3, sss=0.4)
    gu = _gum_ridge("gums_upper", xc, z, y, hw * 0.78, True, gums_m)
    gl = _gum_ridge("gums_lower", xc, z - 0.0005, y + 0.0015, hw * 0.72, False, gums_m)
    parts = [cav, up, lo, gu, gl, tg]
    if hd is not None:
        print(f"mouth interior: {_behind_skin(hd, parts)} vertices pushed behind the skin")
    return parts


# ------------------------------------------------------------------ hair and stubble


def _hairline(az: np.ndarray) -> np.ndarray:
    """Lowest normalised scalp height (zn of the skull ellipsoid) carrying hair at each azimuth
    (0 = front, +-pi = back): a man's short cut, ears clear, tapered nape."""
    a = np.degrees(np.abs(az))
    return np.interp(a, [0, 25, 40, 55, 70, 85, 100, 125, 150, 180], [0.50, 0.53, 0.58, 0.50, 0.30, 0.08, 0.08, -0.25, -0.45, -0.52])


_JIT = np.random.default_rng(271).uniform(0, 2 * math.pi, 3)  # fixed phases of the hairline's irregularity


def _edge(az, zn):
    """0 at the hairline, 1 a soft band (GROOM["edge"], wider at the temples) inside it: the hairline is
    irregular (GROOM["edge_jitter"]) and the hair thins and shortens toward it. With edge 0: a hard line."""
    az, zn = np.asarray(az, float), np.asarray(zn, float)
    hl = _hairline(az) + GROOM["edge_jitter"] * (np.sin(5 * az + _JIT[0]) + 0.6 * np.sin(11 * az + _JIT[1]) + 0.4 * np.sin(23 * az + _JIT[2])) / 2.0
    if GROOM["edge"] <= 0:
        return (zn > hl).astype(float)
    temple = np.exp(-(((np.degrees(np.abs(az)) - 62.0) / 16.0) ** 2))
    return np.clip((zn - hl) / (GROOM["edge"] * (1 + 1.5 * temple)), 0, 1)


def _roots(hd, sk, n: int, rng):
    me = hd.data
    me.calc_loop_triangles()
    tris = np.empty(len(me.loop_triangles) * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("vertices", tris)
    tris = tris.reshape(-1, 3)
    co = bp._world_co(hd)
    a, b, c = co[tris[:, 0]], co[tris[:, 1]], co[tris[:, 2]]
    cen = (a + b + c) / 3
    q = sk.norm(cen)
    az = sk.az(cen)
    e = _edge(az, q[:, 2])
    ok = (e > 0) & (np.abs(cen[:, 0] - sk.c[0]) < sk.r[0] * 1.05)
    # ears: keep them clear
    ear = (np.abs(np.degrees(az)) > 70) & (np.abs(np.degrees(az)) < 110) & (q[:, 2] < 0.15)
    ok &= ~ear
    cr = np.cross(b - a, c - a)
    area = np.linalg.norm(cr, axis=1) * ok * (np.maximum(e, 0.12) if GROOM["edge"] > 0 else 1.0)  # thinner toward a soft hairline
    idx = rng.choice(len(tris), size=n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    flip = u + v > 1
    u[flip], v[flip] = 1 - u[flip], 1 - v[flip]
    p = a[idx] + (b[idx] - a[idx]) * u[:, None] + (c[idx] - a[idx]) * v[:, None]
    nrm = cr[idx] / np.linalg.norm(cr[idx], axis=1)[:, None]
    return p, nrm


def _strand(root, nrm, sk, rng, npts: int) -> np.ndarray:
    """One strand marched over a shell just outside the skull ellipsoid. On top (the target's quiff):
    long, standing up off the front hairline, then swept back over the crown with volume that settles
    toward the tip. Sides and nape: short and close, combed back (and up toward the crown), down only
    low on the nape. A soft wave across the strand."""
    q = sk.norm(root)
    az = math.atan2(q[0], -q[1])
    zn = q[2]
    front = max(0.0, math.cos(az))
    H = sk.H
    back = max(0.0, -math.cos(az))
    is_top = zn > 0.42 and abs(az) < math.radians(GROOM["top_az"])
    tl, lf, wv, ts = GROOM["top_len"], GROOM["lift"], GROOM["wave"], GROOM["tousle"]
    e = float(_edge(az, zn)) if GROOM["edge"] > 0 else 1.0
    edge_k = 0.35 + 0.65 * e  # short at a soft hairline
    EDGE_SCALE.append(0.45 + 0.55 * e)  # ... and fine
    if is_top:  # the top: long, rising off the hairline then swept back over the crown
        length = H * (tl[0] + tl[1] * front) * rng.uniform(0.85, 1.12) * edge_k
        lift = 0.06 + lf * front**2 * min(1.0, (zn - 0.42) / 0.25 + 0.4)
    else:  # short sides and nape, lying close
        length = H * (GROOM["side_len"] + 0.03 * back) * rng.uniform(0.85, 1.15) * edge_k
        lift = 0.012
    phase = rng.uniform(0, 2 * math.pi)
    wave = H * rng.uniform(*wv) * (1.0 if is_top else 0.3)
    # tousled: each strand's comb direction turned by its own small angle (and a slow wander along it)
    turn = rng.normal(GROOM["sweep"] * front, ts) if is_top else rng.normal(0, ts * 0.1)  # the front sweeps to one side
    wander = rng.normal(0, ts * 0.6)
    n_steps = 40
    step = length / n_steps
    # the shell starts at the root's own depth (where the forehead lies inside the skull ellipsoid the hair
    # would otherwise jump forward off the hairline, an overhang read as bangs) and reaches the ellipsoid by mid-length
    r0 = min(1.0, float(np.linalg.norm(q))) if GROOM["root_shell"] else 1.0

    def base(t: float) -> float:
        return r0 + (1.0 - r0) * min(1.0, t / 0.6)

    p = root.copy()
    pts = [p.copy()]
    for i in range(1, n_steps + 1):
        t = i / n_steps
        g = (p - sk.c) / sk.r**2
        g /= np.linalg.norm(g)
        qq = sk.norm(p)
        zz = qq[2]
        azc = math.atan2(qq[0], -qq[1])
        nape = max(0.0, -math.cos(azc)) * max(0.0, 0.2 - zz)
        # back and up everywhere (sides swept back toward the crown), down only low on the nape
        comb = np.array([0.0, 1.0, 0.0]) + np.array([0, 0, 1.0]) * (GROOM["side_up"] * (1 - max(zz, 0)) if not is_top else 0.0)
        comb += np.array([0, 0, -1.0]) * nape * 3.0
        fall = GROOM["back_fall"] * max(0.0, -math.cos(azc))  # behind the ears the hair falls (no crest, no bristle)
        comb = comb * (1 - min(fall, 1.0)) + np.array([0, 0.25, -1.0]) * fall
        tw = turn + wander * t
        comb = comb + np.array([math.sin(tw), 0.0, 0.0]) * np.linalg.norm(comb)
        if i <= 7 and is_top and front > 0.5:
            comb += g * GROOM["root_out"] + np.array([0, -GROOM["root_forward"], GROOM["root_up"]])  # roots stand up off the hairline: the quiff
        d = comb - g * comb.dot(g) * (0.0 if (i <= 7 and is_top) else 1.0)
        d /= max(np.linalg.norm(d), 1e-6)
        p = p + d * step
        k = base(t) + (0.012 + lift * math.sin(min(t, 0.35) / 0.35 * math.pi / 2) * (1 - t) ** 1.1) if (i > 7 or not is_top) else None
        if k is not None:
            r = np.linalg.norm(sk.norm(p))
            if r < k or (t > 0.4 and r > k + 0.01):  # held on the shell: tips lie back down, no spikes
                p = sk.c + (p - sk.c) * (k / r)
        pts.append(p.copy())
    pts = np.array(pts)
    for _ in range(int(GROOM["smooth"])):  # a combed strand: no kinks where the shell clamp or the root step turned it
        pts[1:-1] = 0.5 * pts[1:-1] + 0.25 * (pts[:-2] + pts[2:])
        pts[-1] = 0.5 * pts[-1] + 0.5 * pts[-2]
        rr = np.linalg.norm((pts[1:] - sk.c) / sk.r, axis=1)  # ... kept off the skull
        lo = rr < 1.005
        pts[1:][lo] = sk.c + (pts[1:][lo] - sk.c) * (1.005 / rr[lo])[:, None]
    seg = np.linalg.norm(np.diff(pts, axis=0), axis=1)
    s_ = np.concatenate([[0], np.cumsum(seg)])
    st = np.linspace(0, s_[-1], npts)
    res = np.stack([np.interp(st, s_, pts[:, k]) for k in range(3)], 1)
    tang = np.gradient(res, axis=0)
    tang /= np.maximum(np.linalg.norm(tang, axis=1, keepdims=True), 1e-9)
    side = np.cross(tang, nrm)
    side /= np.maximum(np.linalg.norm(side, axis=1, keepdims=True), 1e-9)
    tt = np.linspace(0, 1, npts)[:, None]
    res += side * wave * np.sin(phase + tt * 2.4 * math.pi) * tt
    return res


def groom(hd, n_guides: int = 3200, children: int = 22, npts: int = 16, seed: int = 72, colour: str | None = None) -> bpy.types.Object:
    rng = np.random.default_rng(seed)
    sk = bp.Skull(hd)
    roots, nrms = _roots(hd, sk, n_guides, rng)
    EDGE_SCALE.clear()
    guides = np.array([_strand(r, n, sk, rng, npts) for r, n in zip(roots, nrms)])
    t = np.linspace(0, 1, npts)[None, :, None]
    strands = []
    spacing = GROOM["clump_spacing"] * sk.H
    for G in guides:
        offs = rng.normal(0, spacing * 0.5, (children, 3))
        frizz = rng.normal(0, GROOM["frizz"] * sk.H, (children, npts, 3)) * t
        clump = 1.0 - 0.8 * t[0] ** 1.1
        if GROOM["spread_roots"]:  # children are the guide moved along the scalp (roots spread, no sideways kink)
            nrm0 = G[1] - G[0]
            nrm0 /= max(np.linalg.norm(nrm0), 1e-9)
            offs -= np.outer(offs @ nrm0, nrm0)
            S = G[None] + offs[:, None, :] * clump[None] + frizz
        else:
            S = G[None] + offs[:, None, :] * clump[None] + frizz
            S[:, 0] = G[0] + offs * 0.1
        strands.append(S)
    strands = np.concatenate(strands).astype(np.float32)
    q = (strands - sk.c) / (sk.r * 1.015)
    rr = np.linalg.norm(q, axis=2, keepdims=True)
    inside = (rr < 1.0) & (q[..., 2:3] > -0.8)
    if GROOM["root_shell"]:  # strands already follow their roots' own shell; only the deep inside is pushed out
        inside &= rr < 0.85
    strands = np.where(inside, sk.c + (strands - sk.c) / np.maximum(rr, 1e-6) * 1.0, strands).astype(np.float32)
    N = len(strands)
    cv = bpy.data.hair_curves.new("hair")
    cv.add_curves([npts] * N)
    cv.position_data.foreach_set("vector", strands.reshape(-1))
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    r0, r1 = GROOM["radius"]
    per = np.repeat(np.array(EDGE_SCALE), children)[:, None] * np.linspace(r0, r1, npts)[None, :]
    rad.data.foreach_set("value", per.astype(np.float32).ravel())
    ob = bpy.data.objects.new("hair", cv)
    bpy.context.scene.collection.objects.link(ob)
    if colour:  # the target's sampled hair colour
        m = bp.hair_material({**bp.GROOM, "colour": colour, "colour_gain": GROOM["colour_gain"], "roughness": GROOM["roughness"], "radial_roughness": 0.6, "random_colour": 0.15})
        m.name = "hair_dark_brown"
        cv.materials.append(m)
    else:
        cv.materials.append(hair_material("hair_dark_brown", 0.86, 0.32))
    print(f"hair: {N} strands x {npts} points")
    return ob, sk


def hair_material(name: str, melanin: float, redness: float, rough: float = 0.42) -> bpy.types.Material:
    """Matte dark brown hair (no coat: dry, not wet)."""
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    h = nt.nodes.new("ShaderNodeBsdfHairPrincipled")
    h.parametrization = "MELANIN"
    info = nt.nodes.new("ShaderNodeHairInfo")
    mr = nt.nodes.new("ShaderNodeMapRange")
    mr.inputs["To Min"].default_value = melanin - 0.05
    mr.inputs["To Max"].default_value = min(1.0, melanin + 0.05)
    nt.links.new(info.outputs["Random"], mr.inputs["Value"])
    nt.links.new(mr.outputs["Result"], h.inputs["Melanin"])
    h.inputs["Melanin Redness"].default_value = redness
    h.inputs["Roughness"].default_value = rough
    h.inputs["Radial Roughness"].default_value = 0.7
    h.inputs["Coat"].default_value = 0.0
    h.inputs["Random Roughness"].default_value = 0.25
    if "Random Color" in h.inputs:
        h.inputs["Random Color"].default_value = 0.12
    nt.links.new(h.outputs[0], out.inputs["Surface"])
    return m


def _tex_lum(hd) -> np.ndarray:
    """Per-vertex luminance of the head's baked texture."""
    return _tex_rgb(hd) @ np.array([0.2126, 0.7152, 0.0722])


def _tex_rgb(hd) -> np.ndarray:
    """Per-vertex colour (as stored, sRGB) of the head's baked texture."""
    img = next(n.image for m in hd.data.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image and n.image.size[0] > 0)
    px = bp._img_px(img)
    H, W, _ = px.shape
    me = hd.data
    uvl = me.uv_layers.active.data
    vuv = np.zeros((len(me.vertices), 2))
    li = np.empty(len(me.loops), dtype=np.int64)
    me.loops.foreach_get("vertex_index", li)
    uvs = np.empty(len(me.loops) * 2)
    uvl.foreach_get("uv", uvs)
    vuv[li] = uvs.reshape(-1, 2)
    return px[np.clip((vuv[:, 1] % 1 * H).astype(int), 0, H - 1), np.clip((vuv[:, 0] % 1 * W).astype(int), 0, W - 1)]


def stubble(hd, mouth: dict, n: int = 26000, seed: int = 73, length: tuple = (0.0008, 0.0018), radius: tuple = (0.000045, 0.000015),
            colour: str | None = None, gain: float = 0.6, name: str = "stubble", edge: float = 0.0) -> bpy.types.Object | None:
    """Very short dark curves over the painted stubble (jaw, chin, cheeks, upper lip): the beard area is
    the lower face where the texture is darker than the cheek skin above it."""
    rng = np.random.default_rng(seed)
    co = bp._world_co(hd)
    lum = _tex_lum(hd)
    me = hd.data
    me.calc_loop_triangles()
    tris = np.empty(len(me.loop_triangles) * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("vertices", tris)
    tris = tris.reshape(-1, 3)
    cen = co[tris].mean(1)
    tl = lum[tris].mean(1)
    z_eye = CHIN_Z + (IMG["chin"] - IMG["right_eye"][1]) * _scale()
    face = (cen[:, 2] < z_eye - 0.035) & (cen[:, 2] > CHIN_Z - 0.03) & (cen[:, 1] < hd.location.y + 0.02)
    cheek_ref = np.median(tl[(cen[:, 2] > z_eye - 0.04) & (cen[:, 2] < z_eye - 0.02) & (cen[:, 1] < hd.location.y - 0.04)]) if face.any() else 0.5
    lips = (np.abs(cen[:, 0] - mouth["xc"]) < mouth["hw"] * 1.0) & (np.abs(cen[:, 2] - mouth["z"]) < 0.007)
    strip = (np.abs(cen[:, 0] - CHIN_FIX[1]) < 0.004) & (cen[:, 2] < mouth["z"]) if CHIN_FIX[1] else np.zeros(len(cen), bool)
    beard = face & (tl < cheek_ref * 0.9) & ~lips & ~strip
    if beard.sum() < 50:
        print("stubble: no beard area found")
        return None
    a, b, c = co[tris[:, 0]], co[tris[:, 1]], co[tris[:, 2]]
    cr = np.cross(b - a, c - a)
    dens = np.clip((cheek_ref * 0.9 - tl) / (cheek_ref * 0.9 * edge), 0, 1) if edge > 0 else np.ones(len(tl))  # soft edge
    area = np.linalg.norm(cr, axis=1) * beard * dens
    idx = rng.choice(len(tris), size=n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    f = u + v > 1
    u[f], v[f] = 1 - u[f], 1 - v[f]
    p = a[idx] + (b[idx] - a[idx]) * u[:, None] + (c[idx] - a[idx]) * v[:, None]
    nrm = cr[idx] / np.linalg.norm(cr[idx], axis=1)[:, None]
    long = length[1] > 0.0025  # a short beard lies along the skin (down the jaw), stubble stands off it
    d = nrm * (0.15 if long else 0.35) + np.array([0, 0, -1.0]) * 0.8 + rng.normal(0, 0.25, (n, 3))
    if long:
        d -= nrm * (d * nrm).sum(1, keepdims=True) * 0.8
    d /= np.linalg.norm(d, axis=1)[:, None]
    L = rng.uniform(*length, n)[:, None] * ((0.45 + 0.55 * dens[idx])[:, None] if edge > 0 else 1.0)
    bend = nrm * L * (0.12 if long else 0.0)
    pts = np.stack([p - nrm * 0.0003, p + d * L * 0.5 + bend, p + d * L], 1).astype(np.float32)
    cv = bpy.data.hair_curves.new(name)
    cv.add_curves([3] * n)
    cv.position_data.foreach_set("vector", pts.reshape(-1))
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    rad.data.foreach_set("value", np.tile(np.array([radius[0], (radius[0] + radius[1]) / 2, radius[1]]), n).astype(np.float32))
    ob = bpy.data.objects.new(name, cv)
    bpy.context.scene.collection.objects.link(ob)
    if colour:  # the target's sampled hair colour, darkened by `gain`
        m = bp.hair_material({**bp.GROOM, "colour": colour, "colour_gain": gain, "roughness": 0.5, "random_colour": 0.15})
        m.name = f"{name}_dark"
        cv.materials.append(m)
    else:
        cv.materials.append(hair_material("stubble_dark", 0.9, 0.25, 0.5))
    print(f"{name}: {n} curves on {int(beard.sum())} faces")
    return ob


def scalp_shadow(hd, sk, colour: str | None = None) -> None:
    """Darken the scalp under the hair (a cut-hair shadow) so no bald skin shows between strands:
    a per-vertex `scalp` weight multiplied into the head's base colour."""
    co = bp._world_co(hd)
    q = sk.norm(co)
    if GROOM["edge"] > 0:
        w = _edge(sk.az(co), q[:, 2]) ** 1.5
    else:
        hl = _hairline(sk.az(co))
        w = np.clip((q[:, 2] - hl) / 0.12, 0, 1)
    a = np.degrees(np.abs(sk.az(co)))
    w *= ~((a > 70) & (a < 110) & (q[:, 2] < 0.15))
    me = hd.data
    attr = me.color_attributes.new("scalp", "FLOAT_COLOR", "POINT")
    col = np.repeat(w[:, None], 4, 1).astype(np.float32)
    col[:, 3] = 1
    attr.data.foreach_set("color", col.ravel())
    for m in me.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        vc = nt.nodes.new("ShaderNodeVertexColor")
        vc.layer_name = "scalp"
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        mix.blend_type = "MIX"
        mix.inputs["B"].default_value = (*_lin(colour, 0.75), 1) if colour else (0.045, 0.028, 0.02, 1)
        sep = nt.nodes.new("ShaderNodeSeparateColor")
        nt.links.new(vc.outputs["Color"], sep.inputs[0])
        fac = nt.nodes.new("ShaderNodeMath")
        fac.operation = "MULTIPLY"
        fac.inputs[1].default_value = 0.85
        nt.links.new(sep.outputs[0], fac.inputs[0])
        nt.links.new(fac.outputs[0], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])


def smile_key(hd, m: dict, value: float = 0.5, bake: bool = False) -> None:
    """A gentle closed-mouth smile as a face shape key on the neutral sculpt (the rest expression at
    `value`): mouth corners up, back and a little out; cheeks lifted; the lips stay together."""
    if hd.data.shape_keys is None:
        hd.shape_key_add(name="Basis", from_mix=False)
    sk = hd.shape_key_add(name="smile_closed", from_mix=False)  # (baked away again when bake=True)
    co = bp._world_co(hd)
    inv3 = np.array(hd.matrix_world.inverted().to_3x3())
    d = np.zeros_like(co)
    front = co[:, 1] < m["y"] + 0.03
    for sgn in (-1, 1):
        cx = m["xc"] + sgn * m["hw"]
        r2 = (co[:, 0] - cx) ** 2 + (co[:, 2] - m["z"]) ** 2 + (co[:, 1] - m["y"] - 0.008) ** 2
        w = np.exp(-r2 / 0.011**2) * front
        d += w[:, None] * np.array([sgn * 0.003, 0.0035, 0.0068])
        ck = (co[:, 0] - (cx + sgn * 0.012)) ** 2 + (co[:, 2] - (m["z"] + 0.022)) ** 2 + (co[:, 1] - m["y"] - 0.01) ** 2
        wc = np.exp(-ck / 0.018**2) * front
        d += wc[:, None] * np.array([sgn * 0.001, -0.002, 0.0036])
    # the lip line between the corners curves up toward them
    xr = np.clip(np.abs(co[:, 0] - m["xc"]) / m["hw"], 0, 1)
    lip = np.exp(-((co[:, 2] - m["z"]) ** 2) / 0.006**2) * (np.abs(co[:, 0] - m["xc"]) < m["hw"]) * front
    d[:, 2] += lip * 0.0026 * xr**2
    loc = np.empty(len(co) * 3, dtype=np.float32)
    sk.data.foreach_get("co", loc)
    loc = loc.reshape(-1, 3) + d @ inv3.T * (value if bake else 1.0)
    if bake:  # Track 1 (beauty): the resting smile is the sculpt itself, no keys left behind
        hd.shape_key_clear()
        hd.data.vertices.foreach_set("co", loc.astype(np.float32).ravel())
        hd.data.update()
        print(f"smile baked into the sculpt at {value}")
        return
    sk.data.foreach_set("co", loc.astype(np.float32).ravel())
    sk.value = value
    print(f"smile_closed shape key at {value}")


def brows(hd, n: int = 5200, seed: int = 74) -> bpy.types.Object | None:
    """Bold dark brows as separate geometry: short flat curves over the painted brows (texels darker than
    the forehead inside the brow boxes of the front image), combed toward the temples."""
    rng = np.random.default_rng(seed)
    co = bp._world_co(hd)
    lum = _tex_lum(hd)
    me = hd.data
    me.calc_loop_triangles()
    tris = np.empty(len(me.loop_triangles) * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("vertices", tris)
    tris = tris.reshape(-1, 3)
    cen = co[tris].mean(1)
    tl = lum[tris].mean(1)
    sel = np.zeros(len(tris), bool)
    for x0, x1 in BROW_X:
        wx0, z0 = _img_to_world(hd, x0, BROW_Y[1])
        wx1, z1 = _img_to_world(hd, x1, BROW_Y[0])
        sel |= (cen[:, 0] > wx0) & (cen[:, 0] < wx1) & (cen[:, 2] > z0) & (cen[:, 2] < z1)
    sel &= cen[:, 1] < hd.location.y - 0.03
    if sel.sum() < 20:
        print("brows: none found")
        return None
    fz = _img_to_world(hd, 0.5, BROW_Y[0] - 0.05)[1]
    ref = np.median(tl[(np.abs(cen[:, 0] - hd.location.x) < 0.03) & (np.abs(cen[:, 2] - fz) < 0.008) & (cen[:, 1] < hd.location.y - 0.03)])
    sel &= tl < ref * 0.62
    a, b, c = co[tris[:, 0]], co[tris[:, 1]], co[tris[:, 2]]
    cr = np.cross(b - a, c - a)
    # denser where the painted brow is darker: a strong core tapering to soft edges and a thin tail
    dark = np.clip((ref * 0.62 - tl) / (ref * 0.3), 0, 1) ** 1.5
    area = np.linalg.norm(cr, axis=1) * sel * dark
    idx = rng.choice(len(tris), size=n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    f = u + v > 1
    u[f], v[f] = 1 - u[f], 1 - v[f]
    p = a[idx] + (b[idx] - a[idx]) * u[:, None] + (c[idx] - a[idx]) * v[:, None]
    nrm = cr[idx] / np.linalg.norm(cr[idx], axis=1)[:, None]
    sgn = np.sign(p[:, 0] - hd.location.x)
    inner = np.clip(1 - np.abs(p[:, 0] - hd.location.x) / 0.03, 0, 1)  # inner brow hairs point up
    d = np.stack([sgn * (1 - 0.7 * inner), np.zeros(n), 0.25 + 0.9 * inner], 1) + rng.normal(0, 0.15, (n, 3))
    d -= nrm * (d * nrm).sum(1, keepdims=True)
    d += nrm * 0.05
    d /= np.linalg.norm(d, axis=1)[:, None]
    L = rng.uniform(0.003, 0.0055, n)[:, None]
    pts = np.stack([p - nrm * 0.0002, p + d * L * 0.5 + nrm * 0.0003, p + d * L], 1).astype(np.float32)
    cv = bpy.data.hair_curves.new("brows")
    cv.add_curves([3] * n)
    cv.position_data.foreach_set("vector", pts.reshape(-1))
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    rad.data.foreach_set("value", np.tile(np.array([0.00005, 0.000035, 0.00001]), n).astype(np.float32))
    ob = bpy.data.objects.new("brows", cv)
    bpy.context.scene.collection.objects.link(ob)
    cv.materials.append(hair_material("brows_dark", 0.93, 0.25, 0.5))
    print(f"brows: {n} curves on {int(sel.sum())} faces")
    return ob


CHIN_FIX = ["mid_x", 0.0]  # the facial midline found by chin_fix (stubble keeps off the strip)


def chin_fix(hd, mouth: dict, half: float = 0.006) -> None:
    """Inpaint the dark vertical strip the image-to-3D bake left down the chin midline (lower lip to
    chin): per vertex near the midline, the colour of the skin 7-11 mm to either side at the same height,
    blended in through a colour attribute (alpha = mask) ahead of the base colour."""
    co = bp._world_co(hd)
    rgb = _tex_rgb(hd)
    front = co[:, 1] < hd.location.y - 0.02
    mid = float(co[np.argmin(np.where(front & (co[:, 2] > mouth["z"]), co[:, 1], np.inf)), 0])  # nose tip
    CHIN_FIX[1] = mid
    band = front & (co[:, 2] > CHIN_Z - 0.025) & (co[:, 2] < mouth["z"] - 0.005)
    ax = np.abs(co[:, 0] - mid)
    ref = band & (ax > 0.007) & (ax < 0.011)
    tgt = band & (ax < half * 1.6)
    zb = np.round(co[:, 2] / 0.002).astype(int)
    sums, cnt = {}, {}
    for z_, c in zip(zb[ref], rgb[ref]):
        sums[z_] = sums.get(z_, 0) + c
        cnt[z_] = cnt.get(z_, 0) + 1
    fix = np.zeros((len(co), 4), np.float32)
    for i in np.nonzero(tgt)[0]:
        z_ = zb[i]
        ks = [k for k in (z_, z_ - 1, z_ + 1) if k in sums]
        if not ks:
            continue
        c = sum(sums[k] for k in ks) / sum(cnt[k] for k in ks)
        lin = np.where(c <= 0.04045, c / 12.92, ((c + 0.055) / 1.055) ** 2.4)
        zt = min(1.0, (co[i, 2] - (CHIN_Z - 0.025)) / 0.006, ((mouth["z"] - 0.005) - co[i, 2]) / 0.003)
        fix[i, :3] = lin
        fix[i, 3] = math.exp(-((ax[i] / half) ** 2) * 1.5) * max(0.0, zt)
    me = hd.data
    attr = me.color_attributes.new("chin_fix", "FLOAT_COLOR", "POINT")
    attr.data.foreach_set("color", fix.ravel())
    for m in me.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        vc = nt.nodes.new("ShaderNodeVertexColor")
        vc.layer_name = "chin_fix"
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        nt.links.new(vc.outputs["Alpha"], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        nt.links.new(vc.outputs["Color"], mix.inputs["B"])
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
    print(f"chin strip inpainted: {int((fix[:, 3] > 0.05).sum())} vertices about x={mid:.4f}")


def squeeze_cowl(bd, hd, clearance: float = 0.004, reach: float = 0.16, max_pull: float = 0.045, fleece_share: float = 0.35) -> None:
    """Hide the neck join inside the chunky scarf: the cowl's inner wall, cut wide where the old (wider)
    head and jaw sat, is pulled in radially onto the new neck and jaw (per angle and height, to the head's
    surface plus `clearance`), fading out by radius `reach` and below the collar; the cream shearling
    collar (bright texels) follows only `fleece_share` of the pull so the lapels keep their shape; skin
    weights are kept."""
    bvh = _bvh(hd)
    co = bp._world_co(bd)
    ax = np.array(NECK_AXIS)
    dx, dy = co[:, 0] - ax[0], co[:, 1] - ax[1]
    r = np.hypot(dx, dy)
    th = np.arctan2(dy, dx)
    nA, zs = 72, np.arange(1.42, 1.66, 0.01)
    rt = np.full((nA, len(zs)), np.nan)
    for i in range(nA):
        a = -math.pi + 2 * math.pi * (i + 0.5) / nA
        for k, z in enumerate(zs):
            o = Vector((ax[0], ax[1], z))
            hit, *_ = bvh.ray_cast(o, Vector((math.cos(a), math.sin(a), 0)), 0.3)
            if hit is not None:
                rt[i, k] = (hit - o).length
    # where the head has no surface at a height (above the jaw at the back etc.), keep the nearest below
    for i in range(nA):
        for k in range(1, len(zs)):
            if np.isnan(rt[i, k]):
                rt[i, k] = rt[i, k - 1]
    rt = np.nan_to_num(rt, nan=0.0)
    ia = ((th + math.pi) / (2 * math.pi) * nA).astype(int) % nA
    kz = np.clip(np.round((co[:, 2] - zs[0]) / 0.01).astype(int), 0, len(zs) - 1)
    sel = (co[:, 2] > 1.42) & (co[:, 2] < CUT_HIGH + 0.01) & (r < reach)
    # inner wall radius per cell
    rin = np.full((nA, len(zs)), np.inf)
    np.minimum.at(rin, (ia[sel], kz[sel]), r[sel])
    delta = np.where(np.isfinite(rin) & (rt > 0), np.clip(rin - rt - clearance, 0.0, max_pull), 0.0)
    # smooth the pull over angle and height so the knit never tears
    for _ in range(4):
        delta = (np.roll(delta, 1, 0) + 2 * delta + np.roll(delta, -1, 0)) / 4
        delta[:, 1:-1] = (delta[:, :-2] + 2 * delta[:, 1:-1] + delta[:, 2:]) / 4
    d = delta[ia, kz]
    rin_v = np.where(np.isfinite(rin[ia, kz]), rin[ia, kz], r)
    fr = np.clip((reach - r) / np.maximum(reach - rin_v, 1e-3), 0, 1)
    fz = np.clip((co[:, 2] - 1.42) / 0.05, 0, 1)
    fz = fz * fz * (3 - 2 * fz)
    trgb = _tex_rgb(bd)
    val = trgb.max(1)
    sat = (val - trgb.min(1)) / np.maximum(val, 1e-6)
    coat = sat > 0.45  # the rust coat (and boots) never move
    share = np.where(coat, 0.0, np.where(val > 0.62, fleece_share, 1.0))
    k = np.where(sel & (r > 1e-4), 1 - d * fr * fz * share / np.maximum(r, 1e-4), 1.0)
    co[:, 0] = ax[0] + dx * k
    co[:, 1] = ax[1] + dy * k
    inv = np.linalg.inv(np.array(bd.matrix_world))
    loc = co @ inv[:3, :3].T + inv[:3, 3]
    bd.data.vertices.foreach_set("co", loc.astype(np.float32).ravel())
    bd.data.update()
    # relax the pulled inner wall and the cut rim into one smooth knit surface (no crumpled shards)
    r2 = np.hypot(co[:, 0] - ax[0], co[:, 1] - ax[1])
    relax = sel & (r2 < np.minimum(rin_v + 0.035, 0.12)) & (co[:, 2] > 1.44)
    bm = bmesh.new()
    bm.from_mesh(bd.data)
    bm.verts.ensure_lookup_table()
    # plus the cut's open rim near the neck and two rings around it (the sawtooth top of the roll)
    rim = {v for v in bm.verts if co[v.index, 2] > 1.42 and r2[v.index] < reach and not coat[v.index] and any(e.is_boundary for e in v.link_edges)}
    for _ in range(3):
        rim |= {w for v in rim for e in v.link_edges for w in e.verts if not coat[w.index]}
    vs = list({bm.verts[i] for i in np.nonzero(relax)[0]} | rim)
    for _ in range(40):
        bmesh.ops.smooth_vert(bm, verts=vs, factor=0.5, use_axis_x=True, use_axis_y=True, use_axis_z=True)
    bm.to_mesh(bd.data)
    bm.free()
    print(f"cowl squeezed: max pull {d.max() * 1000:.0f} mm, {len(vs)} vertices relaxed")


def heal_seams(hd, erode_px: int = 3, grow_px: int = 10) -> None:
    """Remove the dark texels along every UV island edge of the head's atlas (they read as seam lines,
    e.g. down the chin): rasterise the islands, drop a thin rim inside each, and refill rim and gutter by
    growing each island's interior colour outward."""
    from PIL import Image as PImage, ImageDraw, ImageFilter

    me = hd.data
    img = next(n.image for m in me.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image and n.image.size[0] > 0 and "normal" not in n.image.name.lower() and n.image.colorspace_settings.name != "Non-Color")
    W, H = img.size
    me.calc_loop_triangles()
    uv = np.empty(len(me.loops) * 2, dtype=np.float32)
    me.uv_layers.active.data.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    lt = np.empty(len(me.loop_triangles) * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("loops", lt)
    tri = uv[lt.reshape(-1, 3)] * np.array([W, H])
    mask = PImage.new("L", (W, H), 0)
    dr = ImageDraw.Draw(mask)
    for t in tri:
        dr.polygon([tuple(p) for p in t], fill=255)
    inner = np.asarray(mask.filter(ImageFilter.MinFilter(2 * erode_px + 1))) > 0
    px = np.empty(W * H * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(H, W, 4)
    valid = inner.copy()
    acc = px[..., :3] * valid[..., None]
    for _ in range(erode_px + grow_px):
        s = np.zeros_like(acc)
        n = np.zeros(valid.shape, np.float32)
        for dy, dx in ((1, 0), (-1, 0), (0, 1), (0, -1)):
            s += np.roll(acc, (dy, dx), (0, 1))
            n += np.roll(valid, (dy, dx), (0, 1))
        new = ~valid & (n > 0)
        acc[new] = s[new] / n[new][:, None]
        valid |= new
    px[..., :3] = np.where(inner[..., None], px[..., :3], np.where(valid[..., None], acc, px[..., :3]))
    img.pixels.foreach_set(px.ravel())
    img.update()
    img.pack()
    print(f"seams healed: {img.name} {W}x{H}")


# ------------------------------------------------------------------ B2: slimmer body, coat and vest finishes


_LUM = np.array([0.2126, 0.7152, 0.0722])  # linear-RGB luminance weights
_RECIPE: list = [None]  # the recipe being assembled (set by assemble)


def _lin(hexs: str, k: float = 1.0) -> tuple[float, float, float]:
    """Linear RGB of an sRGB hex colour, scaled by k (in sRGB)."""
    h = hexs.lstrip("#")
    c = [min(1.0, k * int(h[i:i + 2], 16) / 255) for i in (0, 2, 4)]
    return tuple(x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in c)


def skin_tone(hd, P: dict, gain=None) -> None:
    """The head's skin after `blender_parts.skin`: subsurface weight and a saturation/value adjustment of the
    baked texture (the red subsurface and the look-dev light push the target's olive tan toward peach)."""
    for m in hd.data.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None:
            continue
        if "sss" in P:
            b.inputs["Subsurface Weight"].default_value = P["sss"]
        if b.inputs["Base Color"].is_linked and (P.get("sat", 1.0) != 1.0 or P.get("value", 1.0) != 1.0):
            hs = nt.nodes.new("ShaderNodeHueSaturation")
            hs.inputs["Saturation"].default_value = P.get("sat", 1.0)
            hs.inputs["Value"].default_value = P.get("value", 1.0)
            nt.links.new(b.inputs["Base Color"].links[0].from_socket, hs.inputs["Color"])
            nt.links.new(hs.outputs["Color"], b.inputs["Base Color"])
        if gain is not None and b.inputs["Base Color"].is_linked:  # toward the target's tan as the look-dev stage renders it
            k = P.get("strength", 1.0)
            mix = nt.nodes.new("ShaderNodeMix")
            mix.data_type = "RGBA"
            mix.blend_type = "MULTIPLY"
            src = b.inputs["Base Color"].links[0].from_socket
            hsv = nt.nodes.new("ShaderNodeSeparateColor")
            hsv.mode = "HSV"
            nt.links.new(src, hsv.inputs[0])
            ramp = nt.nodes.new("ShaderNodeMapRange")  # skin only: teeth and whites (unsaturated) keep their colour
            ramp.inputs["From Min"].default_value, ramp.inputs["From Max"].default_value = 0.25, 0.4
            nt.links.new(hsv.outputs[1], ramp.inputs["Value"])
            nt.links.new(ramp.outputs["Result"], mix.inputs["Factor"])
            nt.links.new(src, mix.inputs["A"])
            mix.inputs["B"].default_value = (*(float(g) ** (2.2 * k) for g in gain), 1.0)
            nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])


def _arm_bones(arm) -> set[str]:
    """Every bone from the upper arms down (hands and fingers included)."""
    out = set()
    for b in arm.data.bones:
        p = b
        while p is not None:
            if p.name in ("LeftArm", "RightArm"):
                out.add(b.name)
                break
            p = p.parent
    return out


def slim(arm, bd, P: dict) -> None:
    """A slimmer man (5:4:7i, B2): the torso's x (shoulders) and y (chest depth) scaled about the spine,
    full between P["z"][1] and P["z"][2], fading out toward the hips and the neck; the arms (by skin weight)
    move in rigidly with the shoulder joints, and the rest bones move with the mesh, so the rig still fits."""
    sx, sy = P["shoulders"], P["chest"]
    z0, z1, z2, z3 = P["z"]
    me = bd.data
    co = np.empty(len(me.vertices) * 3)
    me.vertices.foreach_get("co", co)
    co = co.reshape(-1, 3)
    ramp = np.interp(co[:, 2], [z0, z1, z2, z3], [0, 1, 1, 0])
    arms = _arm_bones(arm)
    gi = {g.index: g.name for g in bd.vertex_groups}
    w_arm = np.zeros(len(co))
    for v in me.vertices:
        tot = sum(g.weight for g in v.groups) or 1.0
        w_arm[v.index] = sum(g.weight for g in v.groups if gi.get(g.group) in arms) / tot
    x_sh = abs((arm.matrix_world @ arm.data.bones["LeftArm"].head_local).x)
    z_sh = (arm.matrix_world @ arm.data.bones["LeftArm"].head_local).z
    r_sh = float(np.interp(z_sh, [z0, z1, z2, z3], [0, 1, 1, 0]))
    # the chest's centre (y) per height, from the torso's own front and back
    yc = np.zeros(len(co))
    for zb in np.arange(z0, z3 + 0.02, 0.02):
        band = (np.abs(co[:, 2] - zb) < 0.012)
        core = band & (np.abs(co[:, 0]) < 0.12) & (w_arm < 0.2)
        if core.sum() > 10:
            yc[band] = 0.5 * (co[core, 1].min() + co[core, 1].max())
    new = co.copy()
    new[:, 0] = co[:, 0] * (1 + (sx - 1) * ramp)
    new[:, 1] = yc + (co[:, 1] - yc) * (1 + (sy - 1) * ramp)
    arm_dx = np.sign(co[:, 0]) * x_sh * (sx - 1) * r_sh
    new[:, 0] = w_arm * (co[:, 0] + arm_dx) + (1 - w_arm) * new[:, 0]
    new[:, 1] = w_arm * co[:, 1] + (1 - w_arm) * new[:, 1]
    me.vertices.foreach_set("co", new.astype(np.float32).ravel())
    me.update()
    bpy.ops.object.select_all(action="DESELECT")
    bpy.context.view_layer.objects.active = arm
    arm.select_set(True)
    bpy.ops.object.mode_set(mode="EDIT")
    for eb in arm.data.edit_bones:
        for end in ("head", "tail"):
            v = getattr(eb, end).copy()
            if eb.name in arms:
                v.x += math.copysign(x_sh * (sx - 1) * r_sh, v.x)
            elif "Shoulder" in eb.name:
                if end == "tail":
                    v.x += math.copysign(x_sh * (sx - 1) * r_sh, v.x)
                else:
                    v.x *= 1 + (sx - 1) * float(np.interp(v.z, [z0, z1, z2, z3], [0, 1, 1, 0]))
            setattr(eb, end, v)
    bpy.ops.object.mode_set(mode="OBJECT")
    print(f"slimmed: shoulders x{sx}, chest depth x{sy}, arms in {x_sh * (1 - sx) * r_sh * 1000:.1f} mm")


def _sock(nt, b, name: str):
    """The socket feeding a BSDF input (a Value node when the input is unlinked)."""
    inp = b.inputs[name]
    if inp.is_linked:
        return inp.links[0].from_socket
    v = nt.nodes.new("ShaderNodeValue")
    v.outputs[0].default_value = inp.default_value
    return v.outputs[0]


def _math(nt, op: str, a, b):
    n = nt.nodes.new("ShaderNodeMath")
    n.operation = op
    for k, x in enumerate((a, b)):
        if isinstance(x, (int, float)):
            n.inputs[k].default_value = x
        else:
            nt.links.new(x, n.inputs[k])
    return n.outputs[0]


def _hint_mask(nt, img, region, h: dict):
    """The kit's soft HSV range mask (display space) of a hint, in nodes, times its region."""
    gam = nt.nodes.new("ShaderNodeGamma")
    gam.inputs["Gamma"].default_value = 1 / 2.2
    nt.links.new(img.outputs["Color"], gam.inputs["Color"])
    hsv = nt.nodes.new("ShaderNodeSeparateColor")
    hsv.mode = "HSV"
    nt.links.new(gam.outputs["Color"], hsv.inputs[0])
    Hh, Ss, Vv = hsv.outputs

    def soft(sock, lo, hi, w):
        a = _math(nt, "MULTIPLY", _math(nt, "ADD", _math(nt, "SUBTRACT", sock, lo), w), 1 / w)
        b = _math(nt, "MULTIPLY", _math(nt, "ADD", _math(nt, "SUBTRACT", hi, sock), w), 1 / w)
        a.node.use_clamp = b.node.use_clamp = True
        return _math(nt, "MULTIPLY", a, b)

    m = _math(nt, "MULTIPLY", soft(Ss, *h["sat"], 0.04), soft(Vv, *h["val"], 0.04))
    lo, hi = h["hue"][0] / 360, h["hue"][1] / 360
    if hi - lo < 1.0:
        m = _math(nt, "MULTIPLY", m, soft(Hh, lo, hi, 6 / 360))
    return _math(nt, "MULTIPLY", m, region) if region is not None else m


def _finish(nt, b, mask, gain=None, values: dict | None = None) -> None:
    """Within `mask`: base colour times `gain` (linear RGB), and BSDF inputs eased to `values`."""
    if gain is not None:
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        mix.blend_type = "MULTIPLY"
        nt.links.new(mask, mix.inputs["Factor"])
        nt.links.new(_sock(nt, b, "Base Color"), mix.inputs["A"])
        mix.inputs["B"].default_value = (*gain, 1.0)
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
    for name, val in (values or {}).items():
        if val is None:
            continue
        src = _sock(nt, b, name)
        out = _math(nt, "ADD", _math(nt, "MULTIPLY", src, _math(nt, "SUBTRACT", 1.0, mask)), _math(nt, "MULTIPLY", mask, val))
        nt.links.new(out, b.inputs[name])


def coat_and_vest(bd, S: dict, sampled: dict, cal: dict | None = None) -> None:
    """After the kit (B2): the coat's leather darker and matte (albedo value scale, rougher, no sheen or
    clear coat: it read glossy salmon), and the vest (its texture range within the vest zone at the front)
    a matte warm-brown knit, its colour gained to the target's sampled vest."""
    mat = bd.data.materials[0]
    nt = mat.node_tree
    b = next(n for n in nt.nodes if n.type == "BSDF_PRINCIPLED")
    img = next(n for n in nt.nodes if n.type == "TEX_IMAGE" and n.image)
    reg = nt.nodes.new("ShaderNodeVertexColor")
    reg.layer_name = "cs_region"
    rs = nt.nodes.new("ShaderNodeSeparateColor")
    nt.links.new(reg.outputs["Color"], rs.inputs[0])
    head, hands, legs = rs.outputs
    body = _math(nt, "MULTIPLY", _math(nt, "SUBTRACT", 1.0, _math(nt, "ADD", head, hands)), _math(nt, "SUBTRACT", 1.0, legs))
    body.node.use_clamp = True
    vest = None
    if S.get("vest") and S.get("vest_zone"):
        hw, za, zb = S["vest_zone"]
        co = bp._world_co(bd)
        yc = float(np.median(co[(np.abs(co[:, 2] - 1.2) < 0.02) & (np.abs(co[:, 0]) < 0.12), 1]))
        zone = (np.abs(co[:, 0]) < hw) & (co[:, 2] > za) & (co[:, 2] < zb) & (co[:, 1] < yc)
        attr = bd.data.color_attributes.new("vest_zone", "FLOAT_COLOR", "POINT")
        col = np.zeros((len(co), 4), np.float32)
        col[zone] = 1.0
        col[:, 3] = 1.0
        attr.data.foreach_set("color", col.ravel())
        vz = nt.nodes.new("ShaderNodeVertexColor")
        vz.layer_name = "vest_zone"
        zs = nt.nodes.new("ShaderNodeSeparateColor")
        nt.links.new(vz.outputs["Color"], zs.inputs[0])
        vest = _hint_mask(nt, img, _math(nt, "MULTIPLY", zs.outputs[0], body), S["vest"])
        # gain: the target's sampled vest over the texture's own vest colour (median of the texels in range)
        rgb = _tex_rgb(bd)
        import colorsys as cs

        hsv = np.array([cs.rgb_to_hsv(*c[:3]) for c in rgb[zone]])
        h = S["vest"]
        hh = hsv[:, 0] * 360
        inr = (hsv[:, 1] >= h["sat"][0]) & (hsv[:, 1] <= h["sat"][1]) & (hsv[:, 2] >= h["val"][0]) & (hsv[:, 2] <= h["val"][1]) & (hh >= h["hue"][0]) & (hh <= h["hue"][1])
        tex = np.median(rgb[zone][inr][:, :3], 0) if inr.sum() > 5 else None
        tgt = np.array(_lin(sampled["vest"]))
        gain = None
        if tex is not None:
            src = np.array(_lin("#%02x%02x%02x" % tuple(int(round(x * 255)) for x in tex)))
            gain = tuple(np.clip(tgt / np.maximum(src, 1e-4), 0.3, 3.0))
        V = S.get("vest_finish") or {}
        if gain is not None and V.get("value", 1.0) != 1.0:
            gain = tuple(g * x for g, x in zip(gain, _lin("#ffffff", V["value"])))
        _finish(nt, b, vest, gain, {"Roughness": V.get("roughness", 0.85), "Sheen Weight": V.get("sheen", 0.15), "Coat Weight": V.get("coat", 0.0),
                                    "Specular IOR Level": V.get("specular", 0.3)})
        print(f"vest: {int(inr.sum())} texels in range, texture {tex}, target {sampled['vest']}, gain {gain}")
    for gname, G in (S.get("garments") or {}).items():  # calibrated colour, evened out toward its own median
        h = next(x for x in S["body_hints"] if x["name"] == gname)
        m = _hint_mask(nt, img, None if h["region"] == "any" else body, h)
        if vest is not None:
            m = _math(nt, "MULTIPLY", m, _math(nt, "SUBTRACT", 1.0, vest))
        k = G.get("strength", 1.0)
        gain = tuple(float(g) ** (2.2 * k) for g in (cal or {}).get(gname, (1.0, 1.0, 1.0)))
        _finish(nt, b, m, gain, {"Sheen Weight": G["sheen"]} if G.get("sheen") is not None else None)  # white sheen washes wool out
        if G.get("flatten"):
            import colorsys as cs

            rgb = _tex_rgb(bd)[:, :3]
            hsv = np.array([cs.rgb_to_hsv(*c) for c in rgb])
            hh = hsv[:, 0] * 360
            lo, hi = h["hue"]
            inh = (hh >= lo) & (hh <= hi) if hi - lo < 360 else np.ones(len(hh), bool)
            inr = inh & (hsv[:, 1] >= h["sat"][0]) & (hsv[:, 1] <= h["sat"][1]) & (hsv[:, 2] >= h["val"][0]) & (hsv[:, 2] <= h["val"][1])
            med = np.median(rgb[inr], 0)
            lin = np.where(med <= 0.04045, med / 12.92, ((med + 0.055) / 1.055) ** 2.4) * np.array(gain)
            mix = nt.nodes.new("ShaderNodeMix")
            mix.data_type = "RGBA"
            nt.links.new(_math(nt, "MULTIPLY", m, G["flatten"]), mix.inputs["Factor"])
            nt.links.new(_sock(nt, b, "Base Color"), mix.inputs["A"])
            mix.inputs["B"].default_value = (*lin, 1.0)
            nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
        if G.get("recolor"):  # the target's hue and saturation, the texture's (calibrated) luminance kept: no khaki or green
            from . import bram

            tc = np.array(bram.garment_colours(_RECIPE[0])[gname])
            tl = np.where(tc <= 0.04045, tc / 12.92, ((tc + 0.055) / 1.055) ** 2.4)
            tl = tl / float(tl @ _LUM)
            src = _sock(nt, b, "Base Color")
            lum = nt.nodes.new("ShaderNodeVectorMath")
            lum.operation = "DOT_PRODUCT"
            nt.links.new(src, lum.inputs[0])
            lum.inputs[1].default_value = tuple(_LUM)
            sc = nt.nodes.new("ShaderNodeVectorMath")
            sc.operation = "SCALE"
            sc.inputs[0].default_value = tuple(float(x) for x in tl)
            nt.links.new(lum.outputs["Value"], sc.inputs["Scale"])
            mix = nt.nodes.new("ShaderNodeMix")
            mix.data_type = "RGBA"
            nt.links.new(_math(nt, "MULTIPLY", m, G["recolor"]), mix.inputs["Factor"])
            nt.links.new(src, mix.inputs["A"])
            nt.links.new(sc.outputs["Vector"], mix.inputs["B"])
            nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
        rc = f", recolor {G['recolor']}" if G.get("recolor") else ""
        print(f"{gname}: gain {tuple(round(x, 3) for x in gain)}, flatten {G.get('flatten', 0)}{rc}")
    C = S.get("coat")
    if C:
        coat_h = next(h for h in S["body_hints"] if h["name"] == "coat")
        m = _hint_mask(nt, img, body, coat_h)
        if vest is not None:
            m = _math(nt, "MULTIPLY", m, _math(nt, "SUBTRACT", 1.0, vest))
        v = C.get("value", 1.0)
        _finish(nt, b, m, _lin("#ffffff", v) if v != 1.0 else None,
                {"Roughness": C.get("roughness"), "Sheen Weight": C.get("sheen"), "Coat Weight": C.get("coat"), "Specular IOR Level": C.get("specular")})
        print(f"coat finish: value x{v}, roughness {C.get('roughness')}, sheen {C.get('sheen')}, coat {C.get('coat')}, specular {C.get('specular')}")


# ------------------------------------------------------------------ assemble

# Kit hints for Bram's body (texture HSV, display space) and the target palette (sampled from the
# isolated target crop, white-balanced to its grey backdrop; see bram.palette()). B1 to B1d used these
# constants; from B2 every setting is a recipe value (`characters.bram.candidates.<name>`, 5:4:7d).
NO_GAIN = {"coat"}
BODY_HINTS = [
    {"name": "coat", "kind": "leather", "hue": (6, 26), "sat": (0.5, 1.0), "val": (0.3, 1.0), "region": "body"},
    {"name": "shearling", "kind": "wool", "hue": (0, 360), "sat": (0.0, 0.3), "val": (0.62, 1.0), "region": "any"},
    {"name": "scarf", "kind": "knit", "hue": (0, 360), "sat": (0.0, 0.35), "val": (0.3, 0.62), "region": "any"},
    {"name": "trousers", "kind": "cloth", "hue": (0, 360), "sat": (0.0, 1.0), "val": (0.0, 0.28), "region": "legs"},
    {"name": "boots", "kind": "leather", "hue": (8, 36), "sat": (0.35, 1.0), "val": (0.3, 1.0), "region": "legs"},
]
GROOM = {"top_len": (0.20, 0.12), "lift": 0.62, "wave": (0.006, 0.012), "tousle": 0.0, "colour_gain": 1.0, "roughness": 0.42,
         "top_az": 105.0, "root_forward": 0.3, "root_up": 0.0, "root_out": 1.8, "side_len": 0.045,
         "side_up": 0.35, "back_fall": 0.0, "root_shell": False, "sweep": 0.0,
         "edge": 0.0, "edge_jitter": 0.0, "clump_spacing": 0.022, "radius": (0.00042, 0.00009), "frizz": 0.0003,
         "spread_roots": False, "smooth": 0}
EDGE_SCALE: list = []  # per guide: radius factor (fine strands toward a soft hairline)


def _plain(x):
    """Settings as plain python: None-valued keys dropped (a key left out takes the builder's default)."""
    if isinstance(x, dict):
        return {k: _plain(v) for k, v in x.items() if v is not None}
    if isinstance(x, list):
        return [_plain(v) for v in x]
    return x


def configure(S: dict) -> None:
    """Point the module's proportions at a candidate's settings."""
    global HEAD_H, CHIN_Z, CUT_LOW, CUT_HIGH, SMILE, HEAD_Y
    HEAD_H, CHIN_Z, SMILE = S["head_h"], S["chin_z"], S.get("smile", 0)
    HEAD_Y = S.get("head_y") or 0.0
    CUT_LOW, CUT_HIGH = S["cut"]
    IMG.clear()
    IMG.update(S["img"])
    EYES.clear()
    EYES.update(S.get("eyes") or {"iris_frac": 0.58})
    EYE_DEPTH[0] = S.get("eye_depth", 0.8)
    EYE_SIZE[0] = (S.get("eye_open") or {}).get("size", 1.0)
    G = S.get("groom") or {}
    GROOM.update({k: G[k] for k in GROOM if k in G})


def _edges(bd) -> np.ndarray:
    e = np.empty(len(bd.data.edges) * 2, dtype=np.int64)
    bd.data.edges.foreach_get("vertices", e)
    return e.reshape(-1, 2)


def _diffuse(disp: np.ndarray, E: np.ndarray, free: np.ndarray, n: int) -> np.ndarray:
    """Smooth a per-vertex displacement over the mesh edges `n` times (only `free` vertices change):
    neighbours move together, so a garment folds or loosens without tearing."""
    for _ in range(n):
        acc = np.zeros_like(disp)
        cnt = np.zeros(len(disp))
        np.add.at(acc, E[:, 0], disp[E[:, 1]])
        np.add.at(acc, E[:, 1], disp[E[:, 0]])
        np.add.at(cnt, E[:, 0], 1)
        np.add.at(cnt, E[:, 1], 1)
        avg = acc / np.maximum(cnt, 1)[:, None]
        disp[free] = 0.5 * disp[free] + 0.5 * avg[free]
    return disp


def open_collar(bd, P: dict) -> None:
    """B2e: the coat's stand-up shearling collar folded back into open lapels lying on the shoulders, and the
    knit cowl loosened into a loop that sits lower on the chest (5:4:7i). The collar (everything above
    `hinge_z` around the sides and back of the neck, except the scarf) turns outward and down by up to
    `fold` degrees about its own base, more the higher it stands; the scarf's texels (mid-value, unsaturated)
    widen by `scarf_out` of their radius and drop by `scarf_drop`, most at the top of the roll. Both
    displacements are diffused over the mesh so the surface stays whole; the rust coat below never moves."""
    co = bp._world_co(bd)
    ax = np.array(NECK_AXIS)
    dx, dy = co[:, 0] - ax[0], co[:, 1] - ax[1]
    r = np.hypot(dx, dy)
    th = np.arctan2(dy, dx)
    ux, uy = dx / np.maximum(r, 1e-6), dy / np.maximum(r, 1e-6)
    trgb = _tex_rgb(bd)
    val = trgb.max(1)
    sat = (val - trgb.min(1)) / np.maximum(val, 1e-6)
    E = _edges(bd)
    # the scarf by its texels (mid-value, unsaturated), as a majority over each vertex's neighbourhood: the
    # fleece's own darker texels must not be torn off the collar
    sc = ((sat < 0.45) & (val > 0.25) & (val <= 0.62)).astype(float)[:, None]
    sc = _diffuse(sc, E, np.ones(len(sc), bool), P.get("label_smooth", 0))[:, 0]
    scarf = (sc > 0.5) & (r < 0.2) & (co[:, 2] > 1.25)
    disp = np.zeros_like(co)
    hz = P.get("hinge_z", 1.49)
    f0 = P.get("front", 0.5)
    front = np.clip((-np.sin(th) - f0) / (0.85 - f0), 0, 1)  # 1 facing forward (the open lapels stay as they are)
    zone = (co[:, 2] > hz) & (r < P.get("reach", 0.24)) & ~scarf
    # the hinge radius per angle: the collar's radius at its base
    nA = 36
    ia = ((th + math.pi) / (2 * math.pi) * nA).astype(int) % nA
    base = (np.abs(co[:, 2] - hz) < 0.015) & (r < P.get("reach", 0.24)) & ~scarf
    rh = np.full(nA, np.nan)
    for i in range(nA):
        m = base & (ia == i)
        if m.sum():
            rh[i] = np.percentile(r[m], 70)
    good = np.isfinite(rh)
    rh = np.interp(np.arange(nA), np.nonzero(good)[0], rh[good], period=nA) if good.any() else np.full(nA, 0.15)
    h = co[:, 2] - hz
    rr = r - rh[ia]
    lift = np.clip(h / P.get("fold_span", 0.08), 0, 1)
    lift = lift * lift * (3 - 2 * lift)
    # per angle, the collar's lean (its upper part's centroid seen from the hinge), turned to lie `lie` degrees
    # below horizontal, outward: up to `fold` degrees
    up = zone & (lift > 0.5)
    alpha = np.full(nA, np.nan)
    for i in range(nA):
        m = up & (ia == i)
        if m.sum() > 3:
            alpha[i] = math.atan2(float(h[m].mean()), float(rr[m].mean()))
    good = np.isfinite(alpha)
    alpha = np.interp(np.arange(nA), np.nonzero(good)[0], alpha[good], period=nA) if good.any() else np.full(nA, math.pi / 2)
    want = np.clip(alpha + np.radians(P.get("lie", 25.0)), 0, np.radians(P.get("fold", 60.0)))
    for _ in range(int(P.get("fold_smooth", 0))):  # neighbouring angles fold alike (no lone flap)
        want = (np.roll(want, 1) + 2 * want + np.roll(want, -1)) / 4
    phi = want[ia] * lift * (1 - front * (1 - P.get("front_fold", 0.0)))  # the lapels' tops roll back by `front_fold`
    # rotate (radial, z) about the hinge (rh, hz): up turns outward, the collar folds back onto the shoulder
    nr = rr * np.cos(phi) + h * np.sin(phi)
    nz = -rr * np.sin(phi) + h * np.cos(phi)
    sq = P.get("squash", 1.0)  # the collar's height above the hinge kept (a lower stand, no exposed thin edge)
    nz = np.where(nz > 0, nz * (1 - (1 - sq) * (1 - front)), nz)
    dr = np.where(zone, (rh[ia] + nr) - r, 0.0)
    dz = np.where(zone, (hz + nz) - co[:, 2], 0.0)
    disp[:, 0] = dr * ux
    disp[:, 1] = dr * uy
    disp[:, 2] = dz
    # the scarf: wider and lower, most at the top of the roll
    so, sd = P.get("scarf_out", 0.0), P.get("scarf_drop", 0.0)
    wz = np.clip((co[:, 2] - 1.38) / 0.2, 0, 1)
    sdr = np.where(scarf, so * r * wz, 0.0)
    disp[:, 0] += sdr * ux
    disp[:, 1] += sdr * uy
    disp[:, 2] -= np.where(scarf, sd * wz, 0.0)
    cap = P.get("scarf_cap")
    if cap:  # the scarf's back wall, once hidden behind the standing collar, pressed down to `cap` (m)
        zz = co[:, 2] + disp[:, 2]
        disp[:, 2] -= np.where(scarf & (zz > cap), (zz - cap) * 0.7, 0.0)
    coat = (sat > 0.45) & ~zone
    free = ~coat & (co[:, 2] > 1.3) & (r < 0.3) & ~zone & ~scarf  # in-between vertices follow their neighbours
    disp = _diffuse(disp, E, free, P.get("diffuse", 30))
    co = co + disp
    inv = np.linalg.inv(np.array(bd.matrix_world))
    loc = co @ inv[:3, :3].T + inv[:3, 3]
    bd.data.vertices.foreach_set("co", loc.astype(np.float32).ravel())
    bd.data.update()
    if P.get("relax"):  # the folded collar's ragged top edge (the old cut rim) relaxed into a smooth roll
        bm = bmesh.new()
        bm.from_mesh(bd.data)
        bm.verts.ensure_lookup_table()
        vs = [bm.verts[i] for i in np.nonzero(zone & (lift > 0.2))[0]]
        for _ in range(int(P["relax"])):
            bmesh.ops.smooth_vert(bm, verts=vs, factor=0.5, use_axis_x=True, use_axis_y=True, use_axis_z=True)
        bm.to_mesh(bd.data)
        bm.free()
    print(f"collar opened: {int(zone.sum())} collar vertices folded (max {np.degrees(phi[zone].max()) if zone.any() else 0:.0f} deg), "
          f"{int(scarf.sum())} scarf vertices loosened")


def assemble(recipe: Recipe, name: str, scratch: Path | None = None, settings: dict | None = None) -> Path:
    """Build and save the candidate `characters.bram.candidates.<name>` (its build record beside it);
    with `scratch`, save there only (iteration, no candidate, record or cache entry)."""
    from . import bram
    from .. import variants
    from ..characters import rigged_glb

    raw = settings or variants.bram_settings(recipe, name, build=True)
    S = _plain(raw)
    configure(S)
    glb_body = rigged_glb(recipe, bram.CID)
    glb_head = {"head2": bram.head2_glb, "head3": bram.head3_glb}.get(S["head"], bram.head_glb)(recipe, S["head_variant"])
    single = S["head"] in ("head2", "head3")  # a single-view Hunyuan head (the grin, or the closed mouth of 5:4:15b)
    if not glb_head.exists():
        raise RuntimeError(f"run the `{S['head']}` step first")
    out_dir = scratch or cache.CACHE_DIR / "candidates" / "bram_B"
    blend = out_dir / f"{name}.blend"
    if blend.exists() and scratch is None:
        raise FileExistsError(f"{blend} exists: candidate files are immutable by name; pick the next name")
    _RECIPE[0] = recipe
    sampled = bram.palette(recipe)
    g = S.get("iris_gain", 1.0)
    IRIS[0] = "#%02x%02x%02x" % tuple(min(255, round(g * int(sampled["iris"][i:i + 2], 16))) for i in (1, 3, 5))
    hints = S["body_hints"]
    # the coat takes no palette gain: the kit's gain toward the lit target lifted blue and read salmon (5:4:7i)
    palette = {h["name"]: sampled[h["name"]] for h in hints if h["name"] in sampled and h["name"] not in set(S.get("no_gain", []))}
    cal = bram.lookdev_gain(recipe, S["calibrate"]) if S.get("calibrate") else {}
    if cal:
        print(f"look-dev calibration against {S['calibrate']}: " + ", ".join(f"{k} {tuple(round(x, 3) for x in v)}" for k, v in cal.items()))
    tree = {"v": VERSION, "groom_v": GROOM_VERSION, "settings": S, "iris": IRIS[0], "palette": palette, "sampled": sampled}
    if cal:
        tree["calibration"] = cal
    key = cache.stage_key("assemble", tree, [glb_body.parent.name, glb_head.parent.name], "", "bram-B", None)
    bp._clear()
    arm, bd = body(glb_body)
    if S.get("slim"):
        slim(arm, bd, {"shoulders": 1.0, "chest": 1.0, "z": (0.95, 1.15, 1.5, 1.6), **S["slim"]})
    hd = head(glb_head)  # no neck flare: the plain neck tucks inside the scarf
    bp.skin(hd)
    if S.get("skin"):
        skin_tone(hd, S["skin"], cal.get("skin"))
    heal_seams(hd)
    if S["head"] == "head3":  # the animation head (5:4:15b, 5:4:15h): lips cut apart, teeth, gums and tongue behind them
        mouth = lip_seam(hd, cut=True)
        inner = mouth_interior(mouth, hd)
    else:
        mouth = mouth_frame(hd)  # Track 1 (beauty): no lip cut, no mouth interior
        inner = []
    if SMILE:
        smile_key(hd, mouth, SMILE, bake=True)
    if S.get("chin_fix"):
        chin_fix(hd, mouth)
    else:
        CHIN_FIX[1] = 0.0
    hv = {"img": (IMG["crown"], IMG["chin"]), "h": HEAD_H, "mid_x": IMG["mid_x"], "brow": S.get("brow"), "lid": S.get("lid")}
    extra = []
    if S.get("brows") is not None and S.get("brow"):
        Pb = {"arc": "brow", **S["brows"]}
        if Pb.get("colour") == "target":
            Pb["colour"] = sampled["hair"]
        extra.append(bp.brows(hd, hv, Pb))
    elif S.get("brows") is None:
        extra.append(brows(hd))
    if S.get("lashes") is not None and S.get("lid"):
        Pl = {**S["lashes"], "arc": "lid", "name": "lashes"}
        if Pl.get("colour") == "target":
            Pl["colour"] = sampled["hair"]
        extra.append(bp.brows(hd, hv, Pl))
    squeeze_cowl(bd, hd)
    if S.get("collar"):
        open_collar(bd, S["collar"])
    G = S.get("groom") or {}
    hr, sk = groom(hd, G.get("guides", 3200), G.get("children", 22), 16, G.get("seed", 72), sampled["hair"] if single else None)
    scalp_shadow(hd, sk, sampled["hair"] if single else None)
    B = S.get("beard")
    if B:
        st = stubble(hd, mouth, B.get("n", 26000), 73, tuple(B.get("len", (0.0008, 0.0018))), tuple(B.get("radius", (0.000045, 0.000015))),
                     sampled["hair"], B.get("colour_gain", 0.6), "beard", B.get("edge", 0.0))
    else:
        st = stubble(hd, mouth)
    from ..blender import charshade

    dbg = cache.CACHE_DIR / "charshade" / "bram_B"
    dbg.mkdir(parents=True, exist_ok=True)
    es = eye_spec(hd)
    if single:  # the kit's carve works in the mesh's own coordinates: bake the head's placement in
        for o in [o for o in bpy.data.objects if o.parent == hd]:
            mw = o.matrix_world.copy()
            o.parent = None
            o.matrix_world = mw
        hd.data.transform(hd.matrix_world)
        hd.matrix_world = Matrix.Identity(4)
        bpy.context.view_layer.update()
    if S.get("lid") and S.get("lid_low"):  # the opening drawn on the front: only it is carved, the lids lie on the ball
        es["_front"] = eye_masks(hd, S["lid"], S["lid_low"], S.get("eye_open"))
        if S.get("eye_open"):
            lid_paint(hd, S["lid"], S["lid_low"], S["eye_open"])
    charshade.prepare([hd], eyes=es, hints=False, debug_dir=dbg)
    charshade.skin_hair_cloth([bd, arm], hints, 0.45, palette)
    coat_and_vest(bd, S, sampled, cal)
    for o in [hr] + [x for x in [st, *extra, *inner] if x and x.parent is None]:  # (blender_parts.brows parents its own)
        o.parent = hd
        o.matrix_parent_inverse = hd.matrix_world.inverted()
    bp.bone_parent(hd, arm, "Head")
    out_dir.mkdir(parents=True, exist_ok=True)
    bpy.ops.file.pack_all()
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(blend), compress=True)
    if scratch is not None:
        return blend
    d = cache.prepare("assemble", key)
    (d / "character.blend").write_bytes(blend.read_bytes())
    cache.commit("assemble", key)
    variants.write_record(blend, {"line": "B", "builder": "bram", "name": name, "assemble_key": key,
                                  "upstream": [glb_body.parent.name, glb_head.parent.name], "settings": raw})
    print(f"assembled: {blend} (assemble {key[:12]})")
    return blend
