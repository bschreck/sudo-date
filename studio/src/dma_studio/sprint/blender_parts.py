"""Assemble the part-based character (fidelity sprint B): baseline body cut above the scarf,
generated head aligned to its neck, procedurally groomed hair curves (or a generated hair shell).

Implements 5:4:7e. Everything here is free (bpy only); the result is a self-contained .blend
(textures packed) under `.cache/candidates/<id>_B/` and a content-addressed copy in the
`assemble` stage. A candidate's settings are the recipe variant `characters.<id>.candidates.<name>`
(5:4:7d, resolved by `dma_studio.variants`); a saved candidate is never overwritten, a legacy variant never
rebuilt, and a record of its assemble key and settings is saved beside it (`<name>.json`).
"""

from __future__ import annotations

import colorsys
import json
import math
from pathlib import Path

import numpy as np

from .. import cache
from ..recipe import Recipe
from .parts import (  # the bpy-free part of the candidate spec (its key is computed without Blender)
    GROOM_VERSION,
    HEAD3_H,
    HEAD_H,
    HEADS,
    IMG_CHIN,
    IMG_CROWN,
    KIT_VERSION,
    assemble_key,
    rodin_body_glb,
)

import bpy  # noqa: E402  (after dma_studio imports: bpy must load after pydantic/tomlkit here)
import bmesh  # noqa: E402
from mathutils import Matrix, Vector  # noqa: E402

# Baseline (Meshy) body, world metres, 1.65 m tall, facing -y.
CUT_Z = 1.348  # just above the turtleneck/scarf top; everything above (old head and hair) goes
CHIN_Z = 1.376
COLLAR_TOP = 1.348  # nothing of the old body survives above this
NECK_Y, NECK_R = 0.0, 0.0  # the old head/neck core removed above CUT_Z  # where the new chin sits, a little above the collar
# Groom parameters (B_parts3 values); a candidate's settings may override any of them.
GROOM = {"guides": 520, "children": 70, "seed": 7, "part_az_deg": -32.0, "depth": (0.003, 0.011), "wave_len": (0.12, 0.16),
         "wave_amp": (0.004, 0.009), "clump_spread": 0.32, "frizz": 0.0003, "clump": 0.8, "radius": (0.0005, 0.0001),
         "melanin": (0.46, 0.62), "redness": 0.72, "roughness": 0.26, "volume_scale": 1.07}


def _clear():
    bpy.ops.wm.read_factory_settings(use_empty=True)


def _import(path: Path) -> list[bpy.types.Object]:
    before = set(bpy.data.objects)
    bpy.ops.import_scene.gltf(filepath=str(path))
    return [o for o in bpy.data.objects if o not in before]


def _world_co(ob) -> np.ndarray:
    n = len(ob.data.vertices)
    co = np.empty(n * 3, dtype=np.float64)
    ob.data.vertices.foreach_get("co", co)
    co = co.reshape(n, 3)
    m = np.array(ob.matrix_world)
    return co @ m[:3, :3].T + m[:3, 3]


def body(glb: Path):
    """Baseline rigged body with everything above CUT_Z removed (old head and hair)."""
    objs = _import(glb)
    arm = next(o for o in objs if o.type == "ARMATURE")
    meshes = [o for o in objs if o.type == "MESH"]
    for o in [o for o in meshes if len(o.data.vertices) < 600]:
        bpy.data.objects.remove(o, do_unlink=True)
    me = max([o for o in bpy.data.objects if o.type == "MESH"], key=lambda o: len(o.data.vertices))
    me.name = "body"
    inv = me.matrix_world.inverted()
    bm = bmesh.new()
    bm.from_mesh(me.data)
    bmesh.ops.remove_doubles(bm, verts=bm.verts[:], dist=1e-5)  # glTF splits seams; weld so the cut rim closes
    co_l = inv @ Vector((0, 0, COLLAR_TOP))
    no_l = (inv.to_3x3() @ Vector((0, 0, 1))).normalized()
    geom = bm.verts[:] + bm.edges[:] + bm.faces[:]
    bmesh.ops.bisect_plane(bm, geom=geom, plane_co=co_l, plane_no=no_l, clear_outer=True)
    # between the scarf top and COLLAR_TOP keep the standing collar, drop the old neck/face/hair core
    mw = me.matrix_world
    bm.verts.ensure_lookup_table()
    kill = []
    for v in bm.verts:
        w = mw @ v.co
        if w.z > CUT_Z and math.hypot(w.x, w.y - NECK_Y) < NECK_R:
            kill.append(v)
    bmesh.ops.delete(bm, geom=kill, context="VERTS")
    _cap_cut(bm, mw, COLLAR_TOP)
    bm.to_mesh(me.data)
    bm.free()
    return arm, me


def _cap_cut(bm, mw, z_cut: float) -> None:
    """Close the openings left by the cut (a flat collar top), colouring the cap from its rim's UVs."""
    rim = [e for e in bm.edges if e.is_boundary and all(abs((mw @ v.co).z - z_cut) < 2e-3 for v in e.verts)]
    if not rim:
        return
    res = bmesh.ops.holes_fill(bm, edges=rim, sides=0)
    uv = bm.loops.layers.uv.active
    if uv is None:
        return
    for f in res["faces"]:
        for lp in f.loops:
            others = [l for l in lp.vert.link_loops if l.face is not f and l.face not in res["faces"]]
            if others:
                lp[uv].uv = others[0][uv].uv
        f.smooth = True



# Rodin body (agent A's one-shot, unrigged): above RODIN_LOW, faces whose texture is hair or skin go
# (the old head, neck and hair), the coat collar, scarf and sweater stay; above RODIN_HIGH everything goes.
RODIN_LOW, RODIN_HIGH = 1.315, 1.46
RODIN_CHIN_Z = 1.386
HAIR_VOLUME = None  # (verts, faces) of the Rodin hair sculpt's outer surface, set by body_rodin


def _img_px(img) -> np.ndarray:
    w, h = img.size
    buf = np.empty(w * h * img.channels, dtype=np.float32)
    img.pixels.foreach_get(buf)
    return buf.reshape(h, w, img.channels)[..., :3]


def body_rodin(glb: Path, height: float = 1.65, collar_clear: tuple | None = None, front_clear: tuple | None = None, pale_clear: tuple | None = None, rim_flatten: tuple | None = None,
               keep_front: float | None = None):
    """`collar_clear` = (z_min, radius): also delete everything above z_min within that radius of the neck axis
    (the donor's own collar and the cut's jagged rim, which a separate turtleneck replaces)."""
    objs = _import(glb)
    me = max([o for o in objs if o.type == "MESH"], key=lambda o: len(o.data.vertices))
    me.name = "body"
    bpy.context.view_layer.objects.active = me
    bpy.ops.object.select_all(action="DESELECT")
    me.select_set(True)
    bpy.ops.object.parent_clear(type="CLEAR_KEEP_TRANSFORM")
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
    co = _world_co(me)
    lo, hi = co.min(0), co.max(0)
    s = height / (hi[2] - lo[2])
    me.data.transform(Matrix.Translation(Vector((-(lo[0] + hi[0]) / 2, -(lo[1] + hi[1]) / 2, -lo[2]))))
    me.data.transform(Matrix.Scale(s, 4))
    img = next(n.image for m in me.data.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image and "diffuse" in n.image.name)
    px = _img_px(img)
    bm = bmesh.new()
    bm.from_mesh(me.data)
    uv = bm.loops.layers.uv.active
    kill = []
    vol_v, vol_f, vmap = [], [], {}
    H, W, _ = px.shape
    axis = Vector((0.0, 0.0))
    for f in bm.faces:
        cen = f.calc_center_median()
        z = cen.z
        if z < RODIN_LOW:
            continue
        u = sum(l[uv].uv.x for l in f.loops) / len(f.loops)
        v = sum(l[uv].uv.y for l in f.loops) / len(f.loops)
        r, g, b = (float(c) for c in px[min(H - 1, int((v % 1) * H)), min(W - 1, int((u % 1) * W))])
        hue, sat, val = colorsys.rgb_to_hsv(r, g, b)
        hue *= 360
        warm = 11 <= hue <= 26
        hair = warm and sat >= 0.3 and val < 0.6
        skin_ = warm and 0.33 <= sat <= 0.58 and val >= 0.66
        rad = math.hypot(cen.x - axis.x, cen.y - axis.y)
        if hair and z > 1.33:
            out = (cen - Vector((0, 0.01, 1.50))).normalized()
            if f.normal.dot(out) > 0.0:
                ids = []
                for vv in f.verts:
                    if vv.index not in vmap:
                        vmap[vv.index] = len(vol_v)
                        vol_v.append(vv.co.copy())
                    ids.append(vmap[vv.index])
                vol_f.append(ids)
        face_zone = (z > 1.355 and rad < 0.072) or (z > 1.375 and cen.y < 0.03 and abs(cen.x) < 0.125)
        if keep_front is not None and z < keep_front and cen.y < 0.02:
            hair = skin_ = False  # the scarf's dark knit texels in front are not the old hair
        remnant = collar_clear is not None and z > collar_clear[0] and rad < collar_clear[1]
        # the donor's light sweater rib showing in front between the new turtleneck and the scarf:
        # front_clear = (z_min, half_width, sat_max) of unsaturated faces in front of the neck
        remnant = remnant or (front_clear is not None and z > front_clear[0] and abs(cen.x) < front_clear[1] and cen.y < 0 and sat < front_clear[2])
        # optional pale_clear = (z_min, half_width, sat_max, val_min): the pale grey shards along the scarf's top rim
        remnant = remnant or (pale_clear is not None and z > pale_clear[0] and abs(cen.x) < pale_clear[1] and cen.y < 0 and sat < pale_clear[2] and val > pale_clear[3])
        if z > RODIN_HIGH or hair or skin_ or face_zone or remnant:
            kill.append(f)
    bmesh.ops.delete(bm, geom=kill, context="FACES")
    if rim_flatten is not None:
        # the cut scarf rim and collar shards: squash everything above z0 near the neck toward z0, so the rim is a
        # smooth level edge under the rolled turtleneck instead of jagged spikes
        z0, rmax, k = rim_flatten
        for v in bm.verts:
            if v.co.z > z0 and math.hypot(v.co.x, v.co.y) < rmax:
                v.co.z = z0 + (v.co.z - z0) * k
    bm.to_mesh(me.data)
    bm.free()
    for o in objs:
        if o.name in bpy.data.objects and o is not me:
            bpy.data.objects.remove(o, do_unlink=True)
    global HAIR_VOLUME
    HAIR_VOLUME = (vol_v, vol_f)
    return None, me


def head(glb: Path, chin_z: float = CHIN_Z, stub_z: float = CUT_Z - 0.045, img=(IMG_CROWN, IMG_CHIN), head_h: float = HEAD_H):
    """The generated head, scaled so chin-to-crown is HEAD_H, chin at CHIN_Z, neck stub into the collar."""
    objs = _import(glb)
    meshes = [o for o in objs if o.type == "MESH"]
    bpy.ops.object.select_all(action="DESELECT")
    for o in meshes:
        o.select_set(True)
    bpy.context.view_layer.objects.active = meshes[0]
    if len(meshes) > 1:
        bpy.ops.object.join()
    hd = bpy.context.view_layer.objects.active
    hd.name = "head"
    for o in objs:
        if o.type == "EMPTY":
            # glTF wrapper empties: bake their transform into the mesh
            pass
    bpy.ops.object.parent_clear(type="CLEAR_KEEP_TRANSFORM")
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)
    for o in objs:
        if o.name in bpy.data.objects and o.type == "EMPTY":
            bpy.data.objects.remove(o, do_unlink=True)
    co = _world_co(hd)
    lo, hi = co.min(0), co.max(0)
    total = hi[2] - lo[2]
    crown_f, chin_f = img
    img_span = 1.0 - crown_f  # the mesh spans crown to the bottom of the image
    crown_z = hi[2]
    m_chin = crown_z - total * (chin_f - crown_f) / img_span
    s = head_h / (crown_z - m_chin)
    # neck centre: vertices a little below the chin
    band = co[(co[:, 2] < m_chin - 0.05 * (crown_z - m_chin)) & (co[:, 2] > m_chin - 0.15 * (crown_z - m_chin))]
    nc = band.mean(0) if len(band) else co.mean(0)
    hd.location = (0, 0, 0)
    me = hd.data
    me.transform(Matrix.Translation(Vector((-nc[0], -nc[1], -m_chin))))
    me.transform(Matrix.Scale(s, 4))
    hd.location = (0.0, 0.004, chin_z)
    bpy.context.view_layer.update()
    # drop the shoulders of the bust: keep the neck stub down to below the collar top
    co = _world_co(hd)
    bm = bmesh.new()
    bm.from_mesh(me)
    bm.verts.ensure_lookup_table()
    low = co[:, 2] < stub_z
    band = co[(co[:, 2] < chin_z - 0.015) & (co[:, 2] > chin_z - 0.03)]
    ncx, ncy = (band[:, 0].mean(), band[:, 1].mean()) if len(band) else (0.0, 0.0)
    low |= (co[:, 2] < chin_z - 0.03) & (np.hypot(co[:, 0] - ncx, co[:, 1] - ncy) > 0.058)
    # ear region: bits of leftover hair baked into the bust stick out sideways; the bob covers ears
    z_rel = (co[:, 2] - chin_z) / head_h
    side = (np.abs(co[:, 0]) > 0.43 * head_h) & (z_rel > 0.2) & (z_rel < 0.62) & (co[:, 1] > -0.02)
    kill = [bm.verts[i] for i in np.nonzero(low | side)[0]]
    bmesh.ops.delete(bm, geom=kill, context="VERTS")
    bm.to_mesh(me)
    bm.free()
    for p in me.polygons:
        p.use_smooth = True
    hd["chin_z"] = chin_z
    hd["head_h"] = head_h
    return hd


def skin(hd) -> None:
    """Subsurface skin on the head's own (4k) material."""
    for m in hd.data.materials:
        if m is None or not m.use_nodes:
            continue
        b = next((n for n in m.node_tree.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None:
            continue
        b.inputs["Subsurface Weight"].default_value = 0.22
        b.inputs["Subsurface Radius"].default_value = (1.0, 0.45, 0.25)
        b.inputs["Subsurface Scale"].default_value = 0.012
        if not b.inputs["Roughness"].is_linked:
            b.inputs["Roughness"].default_value = 0.5
        b.inputs["Specular IOR Level"].default_value = 0.4
        b.inputs["Coat Weight"].default_value = 0.04


def blush(hd, hv: dict, P: dict) -> None:
    """Cheek blush as in the target: a soft rosy multiply over the head's texture, weighted by a point colour
    attribute `blush` (Gaussian about the cheek points of the front image, front of the face only)."""
    co = _world_co(hd)
    w = np.zeros(len(co))
    sg = P.get("sigma", 0.016)
    ymin = co[:, 1].min()
    for fx, fy in hv["cheeks"]:
        x, z = _img_to_world(hd, hv, fx, fy)
        w = np.maximum(w, np.exp(-((co[:, 0] - x) ** 2 + (co[:, 2] - z) ** 2) / (2 * sg * sg)))
    w *= np.clip((ymin + 0.06 - co[:, 1]) / 0.03, 0, 1)
    at = hd.data.color_attributes.new("blush", "FLOAT_COLOR", "POINT")
    at.data.foreach_set("color", np.repeat(w[:, None], 4, 1).astype(np.float32).ravel())
    h = P.get("colour", "#e07a70").lstrip("#")
    tint = tuple((int(h[i:i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4))
    for m in hd.data.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_name = "blush"
        fac = nt.nodes.new("ShaderNodeMath")
        fac.operation = "MULTIPLY"
        fac.inputs[1].default_value = P.get("strength", 0.45)
        nt.links.new(attr.outputs["Fac"], fac.inputs[0])
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        mix.blend_type = "MULTIPLY"
        nt.links.new(fac.outputs[0], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        mix.inputs["B"].default_value = (*tint, 1.0)
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
    print(f"blush: strength {P.get('strength', 0.45)}, colour {P.get('colour', '#e07a70')}")


def brow_erase(hd, hv: dict, P: dict, front_png: Path) -> None:
    """Fade the head texture's painted brows (thick, dark, hard-edged) toward the forehead's skin colour, so the
    thinner strand brows define their shape: a point attribute `brow_erase` over the painted brow band (the
    brow arc, widened by P["grow"]), mixed into the base colour by P["strength"]. Skin colour: median of the
    front image over the forehead."""
    from PIL import Image

    a = np.asarray(Image.open(front_png).convert("RGB")).astype(float)
    hh, ww, _ = a.shape
    fx0, fy0, fx1, fy1 = P.get("skin_box", (0.42, 0.26, 0.58, 0.31))
    skin_c = np.median(a[int(fy0 * hh):int(fy1 * hh), int(fx0 * ww):int(fx1 * ww)].reshape(-1, 3), 0) / 255
    co = _world_co(hd)
    crown_f, chin_f = hv["img"]
    s = hv["h"] / (chin_f - crown_f)
    ymin = co[:, 1].min()
    dn = np.full(len(co), 1e9)  # distance to the painted brow's centreline over its local half-thickness
    for mirror in (False, True):
        arc = np.array(hv.get("brow_paint", hv["brow"]), dtype=float)
        if mirror:
            arc[:, 0] = 2 * hv["mid_x"] - arc[:, 0]
        dense = np.concatenate([np.linspace(arc[i], arc[i + 1], 12, endpoint=False) for i in range(len(arc) - 1)] + [arc[-1:]])
        for fx, fy, th in dense:
            x, z = _img_to_world(hd, hv, fx, fy)
            d = np.hypot(co[:, 0] - x, co[:, 2] - z) / ((th + 0.002) * s)
            dn = np.minimum(dn, d)
    front = np.clip((ymin + 0.07 - co[:, 1]) / 0.02, 0, 1)
    sm = lambda x, a, b: np.clip((x - a) / (b - a), 0, 1) ** 2 * (3 - 2 * np.clip((x - a) / (b - a), 0, 1))  # noqa: E731
    keep = P.get("keep", 0.62)  # the inner fraction of the painted brow that stays (toned), the rest is erased
    w = sm(dn, keep - 0.1, keep + 0.1) * (1 - sm(dn, P.get("grow", 1.3), P.get("grow", 1.3) + 0.4)) * front
    tone_w = (1 - sm(dn, keep - 0.1, keep + 0.1)) * front
    if P.get("skin_from_texture", True):
        # the skin colour just around the painted brows, from the head's own texture (matches it exactly)
        img = next((n.image for m in hd.data.materials if m and m.use_nodes for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image), None)
        if img is not None:
            tex = _img_px(img)
            th_, tw_ = tex.shape[:2]
            me = hd.data
            nl = len(me.loops)
            uvs = np.empty(nl * 2, dtype=np.float32)
            me.uv_layers.active.data.foreach_get("uv", uvs)
            uvs = uvs.reshape(-1, 2)
            lv = np.empty(nl, dtype=np.int64)
            me.loops.foreach_get("vertex_index", lv)
            band = w[lv]
            # loops just outside the erased band but close to it (forehead and upper lid skin)
            cx = co[lv]
            wpos = co[w > 0.5]
            if len(wpos):
                c0, c1 = wpos.min(0) - 0.006, wpos.max(0) + 0.006
                sel = (band == 0) & np.all((cx >= c0) & (cx <= c1), axis=1) & (cx[:, 2] > wpos[:, 2].mean())  # forehead side only
                if sel.any():
                    samp = tex[np.clip(((uvs[sel, 1] % 1) * th_).astype(int), 0, th_ - 1), np.clip(((uvs[sel, 0] % 1) * tw_).astype(int), 0, tw_ - 1), :3]
                    skin_c = np.percentile(samp, P.get("skin_pct", 50), 0)
    at = hd.data.color_attributes.new("brow_erase", "FLOAT_COLOR", "POINT")
    at.data.foreach_set("color", np.repeat(w[:, None], 4, 1).astype(np.float32).ravel())
    at2 = hd.data.color_attributes.new("brow_tone", "FLOAT_COLOR", "POINT")
    at2.data.foreach_set("color", np.repeat(tone_w[:, None], 4, 1).astype(np.float32).ravel())
    lin = tuple(float(c) ** 2.2 for c in skin_c)
    for m in hd.data.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_name = "brow_erase"
        fac = nt.nodes.new("ShaderNodeMath")
        fac.operation = "MULTIPLY"
        fac.inputs[1].default_value = P.get("strength", 0.85)
        nt.links.new(attr.outputs["Fac"], fac.inputs[0])
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        nt.links.new(fac.outputs[0], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        mix.inputs["B"].default_value = (*lin, 1.0)
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
        if P.get("tone"):
            ht = P["tone"].lstrip("#")
            attr2 = nt.nodes.new("ShaderNodeAttribute")
            attr2.attribute_name = "brow_tone"
            fac2 = nt.nodes.new("ShaderNodeMath")
            fac2.operation = "MULTIPLY"
            fac2.inputs[1].default_value = P.get("tone_strength", 0.5)
            nt.links.new(attr2.outputs["Fac"], fac2.inputs[0])
            mix2 = nt.nodes.new("ShaderNodeMix")
            mix2.data_type = "RGBA"
            nt.links.new(fac2.outputs[0], mix2.inputs["Factor"])
            nt.links.new(mix.outputs["Result"], mix2.inputs["A"])
            mix2.inputs["B"].default_value = (*((int(ht[i:i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4)), 1.0)
            nt.links.new(mix2.outputs["Result"], b.inputs["Base Color"])
    print(f"brow erase: {int((w > 0.5).sum())} vertices toward #%02x%02x%02x" % tuple(int(c * 255) for c in skin_c))


def scalp_tint(hd, sk: "Skull", P: dict) -> None:
    """Darken the scalp under the groom toward the hair colour (no skin-coloured gaps at the part or hairline):
    a point attribute `scalp` (1 above the hairline, soft edge P["edge"] in normalised height) mixed into the
    head's base colour by P["strength"]."""
    co = _world_co(hd)
    zn = sk.norm(co)[:, 2]
    az = sk.az(co)
    hl = _hairline(az) + P.get("raise", 0.0) * np.clip(np.cos(az), 0, 1) ** 2
    w = np.clip((zn - hl) / P.get("edge", 0.08), 0, 1)
    at = hd.data.color_attributes.new("scalp", "FLOAT_COLOR", "POINT")
    at.data.foreach_set("color", np.repeat(w[:, None], 4, 1).astype(np.float32).ravel())
    h = P.get("colour", "#472c1d").lstrip("#")
    tint = tuple((int(h[i:i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4))
    for m in hd.data.materials:
        if m is None or not m.use_nodes:
            continue
        nt = m.node_tree
        b = next((n for n in nt.nodes if n.type == "BSDF_PRINCIPLED"), None)
        if b is None or not b.inputs["Base Color"].is_linked:
            continue
        src = b.inputs["Base Color"].links[0].from_socket
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_name = "scalp"
        fac = nt.nodes.new("ShaderNodeMath")
        fac.operation = "MULTIPLY"
        fac.inputs[1].default_value = P.get("strength", 0.85)
        nt.links.new(attr.outputs["Fac"], fac.inputs[0])
        mix = nt.nodes.new("ShaderNodeMix")
        mix.data_type = "RGBA"
        nt.links.new(fac.outputs[0], mix.inputs["Factor"])
        nt.links.new(src, mix.inputs["A"])
        mix.inputs["B"].default_value = (*tint, 1.0)
        nt.links.new(mix.outputs["Result"], b.inputs["Base Color"])
        if P.get("no_sss") and not b.inputs["Subsurface Weight"].is_linked:  # no orange glow through the part
            inv = nt.nodes.new("ShaderNodeMath")
            inv.operation = "MULTIPLY_ADD"
            inv.inputs[1].default_value = -b.inputs["Subsurface Weight"].default_value
            inv.inputs[2].default_value = b.inputs["Subsurface Weight"].default_value
            nt.links.new(attr.outputs["Fac"], inv.inputs[0])
            nt.links.new(inv.outputs[0], b.inputs["Subsurface Weight"])
    print(f"scalp tint: {int((w > 0.5).sum())} vertices")


def paint_out(bd, P: dict) -> None:
    """Paint dark marks (val < P["val"]) inside a box (P["box"] = x0, x1, z0, z1, world) out of the body's texture
    with the median colour of the light texels around them (the Rodin coat's cuff buttons)."""
    import colorsys

    img = next(n.image for m in bd.data.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image and "diffuse" in n.image.name)
    W, H = img.size
    px = np.empty(W * H * 4, dtype=np.float32)
    img.pixels.foreach_get(px)
    px = px.reshape(H, W, 4)
    x0, x1, z0, z1 = P["box"]
    bm = bmesh.new()
    bm.from_mesh(bd.data)
    uv = bm.loops.layers.uv.active
    mw = bd.matrix_world
    from PIL import Image, ImageDraw

    mask_im = Image.new("L", (W, H), 0)
    dr = ImageDraw.Draw(mask_im)
    n = 0
    for f in bm.faces:
        c = mw @ f.calc_center_median()
        if x0 <= c.x <= x1 and z0 <= c.z <= z1:
            cs = np.array([px[min(H - 1, int((l[uv].uv.y % 1) * H)), min(W - 1, int((l[uv].uv.x % 1) * W)), :3] for l in f.loops]).mean(0)
            if P.get("face_filter", True) and ((cs.max() - cs.min()) / max(cs.max(), 1e-6) > P.get("sat", 0.3) or cs.max() < 0.5):
                continue  # only faces of the light, unsaturated cuff (shearling), not the hand or the coat
            dr.polygon([((l[uv].uv.x % 1) * W, (l[uv].uv.y % 1) * H) for l in f.loops], fill=255)
            n += 1
    bm.free()
    inside = np.asarray(mask_im) > 0  # rows = v (pixel rows run bottom-up, like Blender's pixels)
    rgb = px[..., :3]
    val = rgb.max(2)
    dark = inside & (val < P.get("val", 0.25))
    sat_ = (rgb.max(2) - rgb.min(2)) / np.maximum(val, 1e-6)
    light = rgb[inside & (val > 0.5) & (sat_ < P.get("sat", 0.3))]
    if not dark.any() or not len(light):
        print("paint_out: nothing to paint")
        return
    col = np.median(light, 0)
    grow = dark.copy()
    for _ in range(3):  # cover the anti-aliased rim too
        grow = grow | np.roll(grow, 1, 0) | np.roll(grow, -1, 0) | np.roll(grow, 1, 1) | np.roll(grow, -1, 1)
    grow &= inside
    rgb[grow] = col
    px[..., :3] = rgb
    img.pixels.foreach_set(px.ravel())
    img.update()
    img.pack()
    print(f"paint_out: {int(grow.sum())} texels over {n} faces -> {col.round(3)}")


def fleece(bd, P: dict) -> None:
    """Curly fleece on the shearling: a point attribute `fleece` marks texels of the shearling colour; small
    curled voronoi/noise relief is added to the body material's bump height there."""
    import colorsys

    img = next(n.image for m in bd.data.materials for n in m.node_tree.nodes if n.type == "TEX_IMAGE" and n.image and "diffuse" in n.image.name)
    pxa = _img_px(img)
    H, W, _ = pxa.shape
    me = bd.data
    uvl = me.uv_layers.active.data
    nl = len(me.loops)
    uv = np.empty(nl * 2, dtype=np.float32)
    uvl.foreach_get("uv", uv)
    uv = uv.reshape(-1, 2)
    lv = np.empty(nl, dtype=np.int64)
    me.loops.foreach_get("vertex_index", lv)
    rgb = pxa[np.clip(((uv[:, 1] % 1) * H).astype(int), 0, H - 1), np.clip(((uv[:, 0] % 1) * W).astype(int), 0, W - 1)][:, :3]
    mx, mn = rgb.max(1), rgb.min(1)
    sat = (mx - mn) / np.maximum(mx, 1e-6)
    sel = (sat <= P.get("sat", 0.3)) & (mx >= P.get("val", 0.58))
    w = np.zeros(len(me.vertices))
    np.maximum.at(w, lv, sel.astype(float))
    at = me.color_attributes.new("fleece", "FLOAT_COLOR", "POINT")
    at.data.foreach_set("color", np.repeat(w[:, None], 4, 1).astype(np.float32).ravel())
    for m in me.materials:
        nt = m.node_tree
        bump = next((n for n in nt.nodes if n.type == "BUMP"), None)
        if bump is None or not bump.inputs["Height"].is_linked:
            continue
        src = bump.inputs["Height"].links[0].from_socket
        tc = nt.nodes.new("ShaderNodeTexCoord")
        noise = nt.nodes.new("ShaderNodeTexNoise")
        noise.inputs["Scale"].default_value = 180.0
        noise.inputs["Distortion"].default_value = 1.5
        nt.links.new(tc.outputs["Object"], noise.inputs["Vector"])
        vor = nt.nodes.new("ShaderNodeTexVoronoi")
        vor.feature = "SMOOTH_F1"
        vor.inputs["Scale"].default_value = P.get("scale", 260.0)
        nt.links.new(noise.outputs["Color"], vor.inputs["Vector"])  # distorted cells read as curls
        attr = nt.nodes.new("ShaderNodeAttribute")
        attr.attribute_name = "fleece"
        amt = nt.nodes.new("ShaderNodeMath")
        amt.operation = "MULTIPLY"
        nt.links.new(vor.outputs["Distance"], amt.inputs[0])
        nt.links.new(attr.outputs["Fac"], amt.inputs[1])
        amt2 = nt.nodes.new("ShaderNodeMath")
        amt2.operation = "MULTIPLY"
        amt2.inputs[1].default_value = P.get("depth", 1.2)
        nt.links.new(amt.outputs[0], amt2.inputs[0])
        add = nt.nodes.new("ShaderNodeMath")
        add.operation = "ADD"
        nt.links.new(src, add.inputs[0])
        nt.links.new(amt2.outputs[0], add.inputs[1])
        nt.links.new(add.outputs[0], bump.inputs["Height"])
    print(f"fleece: {int(w.sum())} vertices")


def bone_parent(ob, arm, bone: str = "Head") -> None:
    mw = ob.matrix_world.copy()
    ob.parent = arm
    ob.parent_type = "BONE"
    ob.parent_bone = bone
    bpy.context.view_layer.update()
    ob.matrix_world = mw


# ------------------------------------------------------------------ hair groom


class Skull:
    """Ellipsoid fitted to the head above the ears, used as the groom's coordinate frame."""

    def __init__(self, hd):
        co = _world_co(hd)
        top = co[:, 2].max()
        chin = hd["chin_z"]
        H = top - chin
        up = co[co[:, 2] > chin + 0.5 * H]
        self.H = H
        self.chin = chin
        self.top = top
        self.c = np.array([(up[:, 0].min() + up[:, 0].max()) / 2, (up[:, 1].min() + up[:, 1].max()) / 2, chin + 0.6 * H])
        self.r = np.array([(up[:, 0].max() - up[:, 0].min()) / 2, (up[:, 1].max() - up[:, 1].min()) / 2, top - self.c[2]])

    def norm(self, p):
        return (p - self.c) / self.r

    def az(self, p):
        q = self.norm(p)
        return np.arctan2(q[..., 0], -q[..., 1])


def _hairline(az: np.ndarray) -> np.ndarray:
    """Lowest normalised height (zn) of the scalp at each azimuth (0 = front, +-pi = back)."""
    a = np.degrees(np.abs(az))
    return np.interp(a, [0, 40, 62, 80, 105, 135, 180], [0.52, 0.46, 0.30, 0.10, -0.05, -0.45, -0.62])


def _roots(hd, sk: Skull, n: int, rng, raise_front: float = 0.0) -> tuple[np.ndarray, np.ndarray]:
    """Area-weighted random points on the scalp with their normals."""
    me = hd.data
    me.calc_loop_triangles()
    tris = np.empty(len(me.loop_triangles) * 3, dtype=np.int64)
    me.loop_triangles.foreach_get("vertices", tris)
    tris = tris.reshape(-1, 3)
    co = _world_co(hd)
    a, b, c = co[tris[:, 0]], co[tris[:, 1]], co[tris[:, 2]]
    cen = (a + b + c) / 3
    zn = sk.norm(cen)[:, 2]
    azc = sk.az(cen)
    ok = zn > _hairline(azc) + raise_front * np.clip(np.cos(azc), 0, 1) ** 2  # front roots start higher (no wisps)
    cr = np.cross(b - a, c - a)
    area = np.linalg.norm(cr, axis=1) * ok
    idx = rng.choice(len(tris), size=n, p=area / area.sum())
    u, v = rng.random(n), rng.random(n)
    flip = u + v > 1
    u[flip], v[flip] = 1 - u[flip], 1 - v[flip]
    p = a[idx] + (b[idx] - a[idx]) * u[:, None] + (c[idx] - a[idx]) * v[:, None]
    nrm = cr[idx] / np.linalg.norm(cr[idx], axis=1)[:, None]
    return p, nrm


def _face_floor(az: float, lift: float = 0.0) -> float:
    """Lowest normalised height hair may reach over the face at this azimuth (keeps the eyes clear);
    `lift` raises it over the forehead (hair swept up and off the face)."""
    return float(np.interp(abs(math.degrees(az)), [0, 40, 62, 80], [0.34 + lift, 0.30 + lift, 0.0 + 0.5 * lift, -3.0]))


def _guide(root, sk: Skull, rng, npts: int, part_az: float, lift: float) -> np.ndarray:
    """One guide strand: along a shell `lift` outside the skull, away from the side part, then a
    falling bob with a soft wave and an outward flip at the ends."""
    H = sk.H
    shell = sk.r * (1.0 + lift)
    pts = [root.copy()]
    p = sk.c + (root - sk.c) / np.linalg.norm((root - sk.c) / shell)  # onto the shell
    pts.append(p)
    a0 = sk.az(root)
    side = 1.0 if a0 > part_az else -1.0
    front = max(0.0, math.cos(a0))
    step = 0.012 * H
    end_z = sk.chin + rng.uniform(-0.06, 0.09) * H - 0.18 * H * max(0.0, -math.cos(a0))
    s_len = 0.0
    phase = rng.uniform(0, 2 * math.pi)
    flip = rng.uniform(0.0, 0.08)
    wave_k = 2 * math.pi / (rng.uniform(0.3, 0.45) * H)
    # 1) over the scalp shell
    for _ in range(200):
        q = (p - sk.c) / shell
        nrm = q / shell
        nrm /= np.linalg.norm(nrm)
        down = np.array([0, 0, -1.0]) - nrm * (-nrm[2])
        down /= max(np.linalg.norm(down), 1e-6)
        lat = np.cross(nrm, np.array([0, 0, 1.0]))  # tangent toward increasing azimuth... sign below
        lat /= max(np.linalg.norm(lat), 1e-6)
        az = math.atan2(q[0], -q[1])
        # make `lat` point toward +az
        probe = p + lat * 1e-3
        if (math.atan2(((probe - sk.c) / shell)[0], -((probe - sk.c) / shell)[1]) - az + math.pi) % (2 * math.pi) - math.pi < 0:
            lat = -lat
        zn = q[2]
        w_lat = side * (1.6 * front * max(0.0, zn + 0.2)) if abs(az) < math.radians(80) else 0.0
        # back hair: a little toward the nearer side so it wraps rather than parting at the back
        if abs(az) > math.radians(120):
            w_lat = 0.15 * math.copysign(1.0, az)
        d = down * 1.0 + lat * w_lat
        d /= np.linalg.norm(d)
        cand = sk.c + (p + d * step - sk.c) / np.linalg.norm((p + d * step - sk.c) / shell)
        qc = (cand - sk.c) / shell
        if qc[2] < _face_floor(math.atan2(qc[0], -qc[1])):
            # keep the face clear: over the forehead, travel sideways instead of down
            d = lat * (side if abs(az) < math.radians(85) else math.copysign(1.0, az)) + down * 0.08
            d /= np.linalg.norm(d)
            cand = sk.c + (p + d * step - sk.c) / np.linalg.norm((p + d * step - sk.c) / shell)
        p = cand
        pts.append(p)
        s_len += step
        zn = ((p - sk.c) / shell)[2]
        az = math.atan2(((p - sk.c) / shell)[0], -((p - sk.c) / shell)[1])
        if zn < -0.15 and abs(az) > math.radians(68):
            break
        if zn < -0.25 and abs(az) > math.radians(55):
            break
    # 2) the falling bob: down to end_z, flaring out, waves, flipped ends
    horiz = p - sk.c
    horiz[2] = 0
    horiz /= max(np.linalg.norm(horiz), 1e-6)
    z0 = p[2]
    fall = max(z0 - end_z, 0.02)
    m = max(4, int(fall / step))
    tang = np.cross(np.array([0, 0, 1.0]), horiz)
    for i in range(1, m + 1):
        t = i / m
        out = 0.14 * H * t**1.3 + flip * H * max(0.0, (t - 0.7) / 0.3) ** 2
        z = z0 - fall * t + 0.6 * flip * H * max(0.0, (t - 0.75) / 0.25) ** 2
        w = (0.03 + 0.045 * t) * H * math.sin(phase + wave_k * (s_len + fall * t))
        q = np.array([p[0], p[1], z]) + horiz * (out + 0.4 * w) + tang * w * 0.6
        pts.append(q)
    pts = np.array(pts)
    # resample to npts by arc length
    seg = np.linalg.norm(np.diff(pts, axis=0), axis=1)
    s = np.concatenate([[0], np.cumsum(seg)])
    st = np.linspace(0, s[-1], npts)
    return np.stack([np.interp(st, s, pts[:, k]) for k in range(3)], 1)



def _guide_vol(root, sk: Skull, bvh, rng, npts: int, part_az: float, depth: float, G: dict | None = None) -> np.ndarray:
    G = G or GROOM
    """One guide strand flowing over the Rodin hair sculpt: `depth` metres under its outer surface,
    down and away from the side part, until it runs off the sculpt's edge; then a short curled tip."""
    H = sk.H
    step = 0.010 * H
    a0 = sk.az(root)
    side = 1.0 if a0 > part_az else -1.0
    front = max(0.0, math.cos(a0))
    pts = [root.copy()]
    loc, n, _, _ = bvh.find_nearest(Vector(root))
    if loc is None:
        return None
    p = np.array(loc) - np.array(n) * depth
    pts.append(p)
    stuck = 0
    for _ in range(320):
        loc, n, _, _ = bvh.find_nearest(Vector(p))
        n = np.array(n)
        down = np.array([0, 0, -1.0]) - n * (-n[2])
        down /= max(np.linalg.norm(down), 1e-6)
        lat = np.cross(n, np.array([0, 0, 1.0]))
        lat /= max(np.linalg.norm(lat), 1e-6)
        q = sk.norm(p)
        az = math.atan2(q[0], -q[1])
        if (sk.az(p + lat * 1e-3) - az + math.pi) % (2 * math.pi) - math.pi < 0:
            lat = -lat
        w_lat = side * 1.8 * front * max(0.0, q[2] + 0.1) if abs(az) < math.radians(80) else 0.0
        if abs(az) > math.radians(120):
            w_lat = 0.15 * math.copysign(1.0, az)
        d = down + lat * w_lat
        d /= np.linalg.norm(d)
        cand = p + d * step
        qc = sk.norm(cand)
        if qc[2] < _face_floor(math.atan2(qc[0], -qc[1]), G.get("forehead_lift", 0.0)):
            d = lat * (side if abs(az) < math.radians(85) else math.copysign(1.0, az)) + down * 0.08
            d /= np.linalg.norm(d)
            cand = p + d * step
        loc, n2, _, dist = bvh.find_nearest(Vector(cand))
        new = np.array(loc) - np.array(n2) * depth
        if new[2] < sk.chin + G.get("end_dz", 0.02) - 0.03 * max(0.0, -math.cos(a0)):
            break
        # stay outside the skull
        qn = sk.norm(new)
        rr = np.linalg.norm(qn)
        if rr < 1.04 and qn[2] > -0.7:
            new = sk.c + (new - sk.c) * (1.04 / rr)
        moved = np.linalg.norm(new - p)
        if moved < 0.35 * step:
            stuck += 1
            if stuck >= 3:
                break
        else:
            stuck = 0
        p = new
        pts.append(p)
    # curled tip: continue outward and a little up
    last = pts[-1] - pts[-2] if len(pts) > 2 else np.array([0, 0, -step])
    out = p - sk.c
    out[2] = 0
    out /= max(np.linalg.norm(out), 1e-6)
    curl = rng.uniform(*G.get("tip_curl", (0.3, 1.0)))
    if G.get("curl_low_only") and p[2] > sk.chin + 0.35 * H:
        curl = 0.0  # a short guide stopped on the crown: no curled hook up there
    for i in range(1, 6):
        s = i / 5
        p = p + (last / max(np.linalg.norm(last), 1e-6)) * step * (1 - s) + out * step * curl * s + np.array([0, 0, step * 0.5 * curl * s])
        pts.append(p)
    pts = np.array(pts)
    if len(pts) < 4:
        return None
    seg = np.linalg.norm(np.diff(pts, axis=0), axis=1)
    s = np.concatenate([[0], np.cumsum(seg)])
    st = np.linspace(0, s[-1], npts)
    res = np.stack([np.interp(st, s, pts[:, k]) for k in range(3)], 1)
    for _ in range(G.get("smooth", 0)):  # relax kinks from the surface walk (root and tip fixed)
        res[1:-1] = 0.25 * res[:-2] + 0.5 * res[1:-1] + 0.25 * res[2:]
    # waves along the length, stronger toward the tips, along the surface normal and sideways; with
    # `wave_coherence` neighbouring guides share a phase (set by azimuth), so the waves read as big S-wave clumps
    coh = G.get("wave_coherence", 0.0)
    phase = (1 - coh) * rng.uniform(0, 2 * math.pi) + coh * (2.0 * a0 + rng.normal(0, 0.4))
    k = 2 * math.pi / rng.uniform(*G["wave_len"])
    tt = st / max(st[-1], 1e-6)
    amp = (G["wave_amp"][0] + G["wave_amp"][1] * tt) * np.sin(phase + k * st)
    tang = np.gradient(res, axis=0)
    tang /= np.maximum(np.linalg.norm(tang, axis=1, keepdims=True), 1e-9)
    radial = res - sk.c
    radial[:, 2] = 0
    side_v = np.cross(tang, radial)
    side_v /= np.maximum(np.linalg.norm(side_v, axis=1, keepdims=True), 1e-9)
    res[1:] += (side_v * amp[:, None])[1:]
    return res


def groom(hd, sk: Skull, G: dict | None = None, npts: int = 28) -> bpy.types.Object:
    G = {**GROOM, **(G or {})}
    n_guides, children, seed = G["guides"], G["children"], G["seed"]
    rng = np.random.default_rng(seed)
    part_az = math.radians(G["part_az_deg"])  # side part over her right eye (image left)
    roots, nrms = _roots(hd, sk, n_guides, rng, G.get("hairline_raise", 0.0))
    guides = []
    bvh = None
    if HAIR_VOLUME is not None:
        from mathutils.bvhtree import BVHTree

        # inflate the donor's hair sculpt about the new skull, so a larger head still has room under it
        c = Vector(sk.c)
        vsc = G["volume_scale"]
        vsc = Vector(vsc) if isinstance(vsc, (tuple, list)) else Vector((vsc, vsc, vsc))  # (sides, front-back, up)
        vs = [c + Vector([a * b for a, b in zip(v - c, vsc)]) for v in HAIR_VOLUME[0]]
        bvh = BVHTree.FromPolygons(vs, HAIR_VOLUME[1])
    n_fallback = 0
    for r in roots:
        if bvh is not None:
            g = _guide_vol(r, sk, bvh, rng, npts, part_az, depth=rng.uniform(*G["depth"]), G=G)
            if g is None or g[-1, 2] > sk.chin + G.get("max_end", 0.55) * sk.H:
                n_fallback += 1
                if G.get("fallback") == "neighbour":
                    guides.append(None)  # filled below from the nearest volume guide
                    continue
                # stalled on the crown: fall back to the analytic shell groom for this root
                g = _guide(r, sk, rng, npts, part_az, lift=rng.uniform(*G.get("fallback_lift", (0.08, 0.16))))
            guides.append(g)
        else:
            guides.append(_guide(r, sk, rng, npts, part_az, lift=rng.uniform(0.05, 0.15)))
    if any(g is None for g in guides):
        ok = [i for i, g in enumerate(guides) if g is not None]
        r0 = np.array([guides[i][0] for i in ok])
        for i, g in enumerate(guides):
            if g is None:
                j = ok[int(np.argmin(np.linalg.norm(r0 - roots[i], axis=1)))]
                guides[i] = guides[j] + (roots[i] - guides[j][0])  # the neighbour's path, moved to this root
    guides = np.array(guides)  # (G, P, 3)
    t = np.linspace(0, 1, npts)[None, :, None]
    strands = []
    spacing = 0.06 * sk.H
    for g in range(len(guides)):
        Gd = guides[g]
        for _ in range(children):
            off = rng.normal(0, spacing * G["clump_spread"], 3)
            off -= np.dot(off, Gd[0] - sk.c) / np.dot(Gd[0] - sk.c, Gd[0] - sk.c) * (Gd[0] - sk.c) * 0.8  # mostly along the scalp
            frizz = rng.normal(0, G["frizz"] * sk.H, (npts, 3)) * t[0]
            clump = 1.0 - G["clump"] * t[0] ** 0.7
            S = Gd + off * clump + frizz
            S[0] = Gd[0] + off * G.get("root_keep", 0.15)  # roots stay on the scalp
            strands.append(S)
    strands = np.array(strands, dtype=np.float32)
    # keep strands outside the skull ellipsoid (push out radially where they dip in)
    q = (strands - sk.c) / (sk.r * 1.02)
    rr = np.linalg.norm(q, axis=2, keepdims=True)
    inside = (rr < 1.0) & (q[..., 2:3] > -0.6)
    strands = np.where(inside, sk.c + (strands - sk.c) / np.maximum(rr, 1e-6), strands)
    N = len(strands)
    cv = bpy.data.hair_curves.new("hair")
    cv.add_curves([npts] * N)
    cv.position_data.foreach_set("vector", strands.reshape(-1))
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    r = np.tile(np.linspace(G["radius"][0], G["radius"][1], npts), N).astype(np.float32)
    rad.data.foreach_set("value", r)
    ob = bpy.data.objects.new("hair", cv)
    bpy.context.scene.collection.objects.link(ob)
    cv.materials.append(hair_material(G))
    print(f"hair: {N} strands x {npts} points ({n_fallback} of {len(guides)} guides on the shell fallback)")
    return ob


def hair_material(G: dict | None = None) -> bpy.types.Material:
    G = G or GROOM
    m = bpy.data.materials.new("hair_chestnut")
    m.use_nodes = True
    nt = m.node_tree
    for n in list(nt.nodes):
        nt.nodes.remove(n)
    out = nt.nodes.new("ShaderNodeOutputMaterial")
    h = nt.nodes.new("ShaderNodeBsdfHairPrincipled")
    if G.get("colour"):
        # direct colouring with a colour sampled from the target's hair pixels (G["colour"], sRGB hex)
        h.parametrization = "COLOR"
        # colour_gain (sRGB factor): the hair's multiple scattering lifts the rendered colour well above the input,
        # so the sampled colour is scaled down until the rendered median matches the target's
        hx, gain = G["colour"].lstrip("#"), G.get("colour_gain", 1.0)
        h.inputs["Color"].default_value = (*((gain * int(hx[i:i + 2], 16) / 255) ** 2.2 for i in (0, 2, 4)), 1.0)
    else:
        h.parametrization = "MELANIN"
        info = nt.nodes.new("ShaderNodeHairInfo")
        ramp = nt.nodes.new("ShaderNodeMapRange")
        ramp.inputs["To Min"].default_value = G["melanin"][0]
        ramp.inputs["To Max"].default_value = G["melanin"][1]
        nt.links.new(info.outputs["Random"], ramp.inputs["Value"])
        nt.links.new(ramp.outputs["Result"], h.inputs["Melanin"])
        h.inputs["Melanin Redness"].default_value = G["redness"]
    h.inputs["Roughness"].default_value = G["roughness"]
    h.inputs["Radial Roughness"].default_value = G.get("radial_roughness", 0.45)
    h.inputs["Coat"].default_value = 0.0
    h.inputs["Random Roughness"].default_value = 0.2
    if "Random Color" in h.inputs:
        h.inputs["Random Color"].default_value = G.get("random_colour", 0.15)
    nt.links.new(h.outputs[0], out.inputs["Surface"])
    return m


# ------------------------------------------------------------------ assemble




def assemble(recipe: Recipe, name: str = "B_parts3", settings: dict | None = None) -> Path:
    from . import parts
    from .. import variants

    S = settings or variants.parts_settings(recipe, parts.CID, name, build=True)
    blend = cache.CACHE_DIR / "candidates" / f"{parts.CID}_B" / f"{name}.blend"
    if blend.exists():
        raise SystemExit(f"assemble: {blend} exists; candidates are never overwritten (pick a new name)")
    body_src, head_v, front, hair, kit = S["body"], S["head_v"], S.get("front", 2), S.get("hair", "curves"), S.get("kit", True)
    glb_body, glb_head = parts.assemble_inputs(recipe, S)
    hv = HEADS.get(head_v, {"img": (IMG_CROWN, IMG_CHIN), "h": HEAD_H, "mouth": None})
    if not glb_head.exists():
        raise RuntimeError("run the `head` / `head2` / `head3` step first")
    chin = S["chin_z"]
    key = assemble_key(S, (glb_body.parent.name, glb_head.parent.name))
    _clear()
    if body_src == "rodin":
        arm, bd = body_rodin(glb_body, collar_clear=S.get("collar_clear"), front_clear=S.get("front_clear"), pale_clear=S.get("pale_clear"), rim_flatten=S.get("rim_flatten"), keep_front=S.get("keep_front"))
        hd = head(glb_head, chin, 1.328, hv["img"], hv["h"])
        neck_flare(hd)
    else:
        arm, bd = body(glb_body)
        hd = head(glb_head, chin, img=hv["img"], head_h=hv["h"])
    skin(hd)
    sk = Skull(hd)
    Gs = dict(S.get("groom") or {})
    if Gs.get("colour") == "target":
        Gs["colour"] = target_palette(recipe, {"hair_lit": TARGET_MASKED["hair_lit"]})["hair_lit"]
        print(f"hair colour (sampled from the 2D target): {Gs['colour']}")
    hr = groom(hd, sk, Gs) if hair == "curves" else hair_shell(recipe, hd, sk, front)
    if hv.get("mouth") and S.get("mouth_cut", True):
        mouth(hd, hv)
    if hv.get("mouth") and S.get("smile_rest"):
        smile_rest(hd, hv, S["smile_rest"])
    if S.get("brows") and hv.get("brow"):
        Pb = {"arc": S["brows"].get("arc", "brow"), **S["brows"]}
        if Pb.get("colour") == "target":  # the brows take the hair's sampled colour, darkened by their own colour_gain
            Pb["colour"] = Gs.get("colour") or target_palette(recipe, {"hair_lit": TARGET_MASKED["hair_lit"]})["hair_lit"]
        brows(hd, hv, Pb)
    if S.get("lashes") and hv.get("lid"):
        brows(hd, hv, {**S["lashes"], "arc": "lid", "name": "lashes"})
    for box in (S.get("cuff_paint") or {}).get("boxes", []):
        paint_out(bd, {**S["cuff_paint"], "box": box})
    if kit:
        before = set(bpy.data.objects)
        shade_kit(hd, bd, hv, {**S, "_recipe": recipe})
        if S.get("scalp"):
            scalp_tint(hd, sk, S["scalp"])
        if S.get("brow_erase") and hv.get("brow"):
            brow_erase(hd, hv, S["brow_erase"], glb_head.parent / "front.png")
        if S.get("blush") and hv.get("cheeks"):
            blush(hd, hv, S["blush"])
        if S.get("fleece"):
            fleece(bd, S["fleece"])
        if S.get("turtleneck"):
            pal = S.get("palette") or target_palette(recipe, S.get("palette_masked", False))
            turtleneck(hd, S["turtleneck"], pal.get("sweater", "#7a7266"))
        bpy.context.view_layer.update()
        for o in set(bpy.data.objects) - before:
            if o.parent is None:
                mwo = o.matrix_world.copy()
                o.parent = hd
                o.matrix_world = mwo
    if arm is not None:
        bone_parent(hd, arm)
        bone_parent(hr, arm)
    blend.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.file.pack_all()
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(blend), compress=True)
    if not cache.has("assemble", key):  # same settings and meshes under a scratch name: keep the first build
        d = cache.prepare("assemble", key)
        (d / "character.blend").write_bytes(blend.read_bytes())
        (d / "settings.json").write_text(json.dumps(S, indent=1, default=str))
        cache.commit("assemble", key)
    variants.write_record(blend, {"line": "B", "name": name, "assemble_key": key, "upstream": [glb_body.parent.name, glb_head.parent.name], "settings": S})
    print("objects:", sorted(f"{o.name}:{o.type}" for o in bpy.data.objects))
    print(f"assembled: {blend} (assemble {key[:12]})")
    return blend


# Colours sampled from the 2D target crop (coat, scarf) and eyeballed from it (shearling, which is in shade there).
TARGET_PALETTE = {"coat": "#b8862b", "scarf": "#b5604f", "shearling": "#cfc8bb"}
BODY_HINTS = [
    {"name": "coat", "kind": "leather", "hue": (19, 48), "sat": (0.45, 1.0), "val": (0.35, 1.0), "region": "any"},
    {"name": "shearling", "kind": "wool", "hue": (0, 360), "sat": (0.0, 0.22), "val": (0.6, 1.0), "region": "any"},
    {"name": "sweater", "kind": "knit", "hue": (0, 360), "sat": (0.0, 0.25), "val": (0.2, 0.6), "region": "any"},
    {"name": "scarf", "kind": "knit", "hue": (345, 14), "sat": (0.3, 0.85), "val": (0.35, 1.0), "region": "any"},
]


# Sample boxes (pixels of the isolated 2D target crop, 512x1536), each checked by eye to hold only that material,
# and the two iris centres (an annulus around each, pupil and highlight excluded).
TARGET_BOXES = {"coat": (385, 880, 435, 1000), "scarf": (250, 245, 320, 300), "shearling": (180, 240, 215, 280), "skin": (228, 115, 260, 140), "hair": (180, 30, 215, 60)}
TARGET_IRISES = ((275, 84), (365, 86))


# Wider regions with a colour mask (hue degrees, sat, val ranges) and the percentile taken: B_parts4 on.
TARGET_MASKED = {"coat": ((40, 600, 480, 1100), (18, 45), (0.4, 1.0), (0.3, 1.0), 50),
                 "shearling": ((110, 230, 480, 650), (10, 70), (0.05, 0.25), (0.4, 1.0), 75),
                 "sweater": ((258, 215, 368, 262), (0, 360), (0.0, 0.2), (0.2, 1.0), 60),
                 # lit chestnut of her hair (the right side of the target's bob)
                 "hair_lit": ((380, 20, 470, 200), (8, 35), (0.35, 1.0), (0.15, 0.9), 60)}


def target_palette(recipe: Recipe, masked: bool = False) -> dict:
    """Palette and iris colour sampled from the 2D target pixels (medians; iris: 75th percentile of the annulus,
    the median being the dark rim)."""
    from PIL import Image

    k = recipe and cache.read_lock(recipe.scene_id).get("characters.ada", {}).get("concept.isolated")
    a = np.asarray(Image.open(cache.stage_dir("concept", k) / "image.png").convert("RGB")).astype(float)
    hexs = lambda c: "#%02x%02x%02x" % tuple(int(round(x)) for x in c)  # noqa: E731
    out = {n: hexs(np.median(a[y0:y1, x0:x1].reshape(-1, 3), 0)) for n, (x0, y0, x1, y1) in TARGET_BOXES.items()}
    if masked:
        import colorsys

        for n, ((x0, y0, x1, y1), hr, sr, vr, pc) in ({**TARGET_MASKED, **masked} if isinstance(masked, dict) else TARGET_MASKED).items():
            q = a[y0:y1, x0:x1].reshape(-1, 3)
            hsv = np.array([colorsys.rgb_to_hsv(*(c / 255)) for c in q])
            m = (hsv[:, 0] * 360 >= hr[0]) & (hsv[:, 0] * 360 <= hr[1]) & (hsv[:, 1] >= sr[0]) & (hsv[:, 1] <= sr[1]) & (hsv[:, 2] >= vr[0]) & (hsv[:, 2] <= vr[1])
            out[n] = hexs(np.percentile(q[m], pc, 0))
    yy, xx = np.mgrid[0 : a.shape[0], 0 : a.shape[1]]
    ring = []
    for cx, cy in TARGET_IRISES:
        r = np.hypot(xx - cx, yy - cy)
        q = a[(r >= 3) & (r <= 6.5)]
        v = q.max(1)
        ring.append(q[(v > 40) & (v < 200)])
    out["iris"] = hexs(np.percentile(np.concatenate(ring), 75, 0))
    return out


def eye_spec(hd, hv: dict) -> dict:
    """Eye centres from where the eyes are in the source image (the kit's locator assumes a full figure):
    ray-cast the head from the front at each iris, sit the eyeball's centre behind the surface."""
    from mathutils.bvhtree import BVHTree

    me = hd.data
    me.calc_loop_triangles()
    mw = hd.matrix_world
    verts = [mw @ v.co for v in me.vertices]
    bvh = BVHTree.FromPolygons(verts, [tuple(t.vertices) for t in me.loop_triangles])
    crown_f, chin_f = hv["img"]
    s = hv["h"] / (chin_f - crown_f)
    chin = hd["chin_z"]
    radius = 0.5 * hv["open_w"] * s * hv["eye_k"]
    out = {"iris_frac": 0.6, "radius": radius * hv.get("eye_scale", 1.0)}
    for side in ("left", "right"):
        fx, fy = hv[side]
        x = hd.location.x + (fx - hv["mid_x"]) * s
        z = chin + (chin_f - fy) * s
        loc, *_ = bvh.ray_cast(Vector((x, -1.0, z)), Vector((0, 1, 0)))
        y = (loc.y if loc is not None else -0.1) + radius * 0.8
        out[side] = (x, y, z)
    print(f"eyes: {out}")
    return out


def shade_kit(hd, bd, hv: dict, S: dict) -> None:
    """The shared charshade kit, applied at assembly so the .blend renders as-is (--shade none):
    real eyes in the head (hazel-green), and suede / shearling / knit shading with the target palette on the body."""
    from ..blender import charshade

    dbg = cache.CACHE_DIR / "charshade" / "sprint_B"
    dbg.mkdir(parents=True, exist_ok=True)
    pal = S.get("palette") or target_palette(S["_recipe"], S.get("palette_masked", False))
    print(f"palette (sampled from the 2D target): {pal}")
    eyes = {**eye_spec(hd, hv), **S.get("eyes", {})}
    eyes.setdefault("iris_color", pal["iris"])
    if S.get("iris_adjust") and isinstance(eyes["iris_color"], str):
        import colorsys

        hx = eyes["iris_color"].lstrip("#")
        hh, ss, vv = colorsys.rgb_to_hsv(*(int(hx[i:i + 2], 16) / 255 for i in (0, 2, 4)))
        sm, vm = S["iris_adjust"]
        rr, gg, bb = colorsys.hsv_to_rgb(hh, min(1.0, ss * sm), vv * vm)
        eyes["iris_color"] = "#%02x%02x%02x" % (round(rr * 255), round(gg * 255), round(bb * 255))
        print(f"iris: {pal['iris']} -> {eyes['iris_color']}")
    charshade.prepare([hd], eyes=eyes, hints=False, debug_dir=dbg)
    charshade.skin_hair_cloth([bd], S.get("body_hints", BODY_HINTS), S.get("delight", 0.45), pal)



def _mat(name: str, hexcol: str, rough: float, sss: float = 0.0) -> bpy.types.Material:
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    b = m.node_tree.nodes["Principled BSDF"]
    h = hexcol.lstrip("#")
    b.inputs["Base Color"].default_value = (*(((int(h[i:i + 2], 16) / 255) ** 2.2) for i in (0, 2, 4)), 1)
    b.inputs["Roughness"].default_value = rough
    if sss:
        b.inputs["Subsurface Weight"].default_value = sss
        b.inputs["Subsurface Scale"].default_value = 0.004
    return m


def mouth(hd, hv: dict) -> list:
    """Cut a lip seam along the closed mouth and add a simple interior (cavity, teeth, tongue at rest),
    so transferred face shape keys can open the mouth."""
    from mathutils.bvhtree import BVHTree

    crown_f, chin_f = hv["img"]
    s = hv["h"] / (chin_f - crown_f)
    fy, fx0, fx1 = hv["mouth"]
    z = hd["chin_z"] + (chin_f - fy) * s
    x0 = hd.location.x + (fx0 - hv["mid_x"]) * s
    x1 = hd.location.x + (fx1 - hv["mid_x"]) * s
    xc, hw = (x0 + x1) / 2, (x1 - x0) / 2
    me = hd.data
    me.calc_loop_triangles()
    mw = hd.matrix_world
    bvh = BVHTree.FromPolygons([mw @ v.co for v in me.vertices], [tuple(tr.vertices) for tr in me.loop_triangles])
    loc, *_ = bvh.ray_cast(Vector((xc, -1.0, z)), Vector((0, 1, 0)))
    yl = loc.y if loc is not None else -0.1
    inv = mw.inverted()
    bm = bmesh.new()
    bm.from_mesh(me)
    faces = [f for f in bm.faces if (lambda c: abs(c.x - xc) < hw + 0.004 and abs(c.z - z) < 0.006 and c.y < yl + 0.012)(mw @ f.calc_center_median())]
    geom = list({v for f in faces for v in f.verts}) + list({e for f in faces for e in f.edges}) + faces
    res = bmesh.ops.bisect_plane(bm, geom=geom, plane_co=inv @ Vector((0, 0, z)), plane_no=Vector((0, 0, 1)))
    cut = [e for e in res["geom_cut"] if isinstance(e, bmesh.types.BMEdge) and all(abs((mw @ v.co).x - xc) < hw * 0.98 for v in e.verts)]
    bmesh.ops.split_edges(bm, edges=cut)
    bm.to_mesh(me)
    bm.free()
    print(f"mouth: lip seam of {len(cut)} edges at z={z:.4f}, width {2 * hw:.4f}")
    parts_ = []

    def blob(name, scale, at, mat):
        bpy.ops.mesh.primitive_uv_sphere_add(segments=32, ring_count=16, radius=1.0, location=at)
        o = bpy.context.active_object
        o.name = name
        o.scale = scale
        for pl in o.data.polygons:
            pl.use_smooth = True
        o.data.materials.append(mat)
        bpy.context.view_layer.update()
        mwo = o.matrix_world.copy()
        o.parent = hd
        o.matrix_world = mwo
        parts_.append(o)

    blob("mouth_cavity", (hw * 0.7, 0.014, 0.010), (xc, yl + 0.024, z - 0.002), _mat("mouth_cavity", "#2a1012", 0.6))
    teeth = _mat("teeth", "#eee6d8", 0.3, 0.1)
    blob("teeth_upper", (hw * 0.55, 0.006, 0.0032), (xc, yl + 0.0115, z + 0.0034), teeth)
    blob("teeth_lower", (hw * 0.5, 0.0058, 0.0030), (xc, yl + 0.0125, z - 0.0036), teeth)
    blob("tongue", (hw * 0.48, 0.011, 0.0040), (xc, yl + 0.022, z - 0.0065), _mat("tongue", "#b4555a", 0.45, 0.2))
    return parts_


def _img_to_world(hd, hv: dict, fx: float, fy: float) -> tuple[float, float]:
    crown_f, chin_f = hv["img"]
    s = hv["h"] / (chin_f - crown_f)
    return hd.location.x + (fx - hv["mid_x"]) * s, hd["chin_z"] + (chin_f - fy) * s


def _head_bvh(hd):
    from mathutils.bvhtree import BVHTree

    me = hd.data
    me.calc_loop_triangles()
    mw = hd.matrix_world
    return BVHTree.FromPolygons([mw @ v.co for v in me.vertices], [tuple(tr.vertices) for tr in me.loop_triangles])


def smile_rest(hd, hv: dict, P: dict) -> None:
    """Author a `smile_rest` face shape key: the mouth corners up, back and out, the cheeks lifted a little;
    set to P["value"] as her resting expression (a gentle closed-mouth smile). P: value, lift, back, out, sigma."""
    fy, fx0, fx1 = hv["mouth"]
    (x0, z), (x1, _) = _img_to_world(hd, hv, fx0, fy), _img_to_world(hd, hv, fx1, fy)
    bvh = _head_bvh(hd)
    loc, *_ = bvh.ray_cast(Vector(((x0 + x1) / 2, -1.0, z)), Vector((0, 1, 0)))
    yl = loc.y if loc is not None else -0.1
    co = _world_co(hd)
    sg = P.get("sigma", 0.011)
    d = np.zeros_like(co)
    front = np.clip((yl + 0.03 - co[:, 1]) / 0.015, 0, 1)  # only the front of the face
    for cx, sgn in ((x0, -1.0), (x1, 1.0)):
        r2 = (co[:, 0] - cx) ** 2 + (co[:, 2] - z) ** 2
        w = np.exp(-r2 / (2 * sg * sg)) * front
        d[:, 2] += P.get("lift", 0.005) * w
        d[:, 1] += P.get("back", 0.002) * w
        d[:, 0] += sgn * P.get("out", 0.0015) * w
        # the cheek above and outside the corner rises with it
        r2c = (co[:, 0] - (cx + sgn * 0.012)) ** 2 + (co[:, 2] - (z + 0.014)) ** 2
        wc = np.exp(-r2c / (2 * (1.6 * sg) ** 2)) * front
        d[:, 2] += P.get("cheek", 0.0018) * wc
        d[:, 1] -= 0.4 * P.get("cheek", 0.0018) * wc
    inv = np.array(hd.matrix_world.inverted())[:3, :3]
    if P.get("bake"):  # sculpted into the mesh: the head's own resting expression, no shape key
        base = np.empty(len(hd.data.vertices) * 3, dtype=np.float32)
        hd.data.vertices.foreach_get("co", base)
        hd.data.vertices.foreach_set("co", (base.reshape(-1, 3) + P.get("value", 0.5) * d @ inv.T).astype(np.float32).ravel())
        hd.data.update()
        print(f"smile baked: corners lifted {P.get('lift', 0.005) * P.get('value', 0.5) * 1000:.1f} mm")
        return
    if not hd.data.shape_keys:
        hd.shape_key_add(name="Basis", from_mix=False)
    kb = hd.shape_key_add(name="smile_rest", from_mix=False)
    base = np.empty(len(hd.data.vertices) * 3, dtype=np.float32)
    hd.data.vertices.foreach_get("co", base)
    kb.data.foreach_set("co", (base.reshape(-1, 3) + d @ inv.T).astype(np.float32).ravel())
    kb.value = P.get("value", 0.5)
    print(f"smile_rest: corners lifted {P.get('lift', 0.005) * kb.value * 1000:.1f} mm at value {kb.value}")


def brows(hd, hv: dict, P: dict) -> bpy.types.Object:
    """Bold dark brows as separate geometry: short hair strands rooted on the brow arc (measured on the front
    image, mirrored about the midline), lying on the skin, pointing up at the inner end and out along the arc.
    P: per_mm (strands per mm of arc), len (m), radius (root, tip), melanin, redness."""
    rng = np.random.default_rng(P.get("seed", 3))
    arc_key, obname, up_k = P.get("arc", "brow"), P.get("name", "brows"), P.get("up", 1.0)
    bvh = _head_bvh(hd)
    crown_f, chin_f = hv["img"]
    s = hv["h"] / (chin_f - crown_f)
    strands = []
    npts = 5
    for mirror in (False, True):
        arc = np.array(hv[arc_key], dtype=float)
        if mirror:
            arc[:, 0] = 2 * hv["mid_x"] - arc[:, 0]
        # densely resample the arc (outer -> inner)
        seg = np.linalg.norm(np.diff(arc[:, :2], axis=0), axis=1)
        cs = np.concatenate([[0], np.cumsum(seg)])
        L = cs[-1] * s
        n = int(P.get("per_mm", 9) * L * 1000)
        for _ in range(n):
            u = rng.random()
            a = np.interp(u * cs[-1], cs, np.arange(len(arc)))
            i = min(int(a), len(arc) - 2)
            f = a - i
            pt = arc[i] * (1 - f) + arc[i + 1] * f
            tan2 = arc[i] - arc[i + 1]  # toward the outer end, image coords
            fx = pt[0]
            t = rng.uniform(-1, 1)
            # soft edges (P["soft"]): fewer hairs toward the band's edges and the outer tail, so the brow reads as
            # hairs thinning out into the skin instead of a drawn line with a hard border
            if rng.random() > (1.0 - P.get("soft", 0.0) * abs(t) ** P.get("soft_pow", 1.5)) * (1.0 - P.get("taper", 0.0) * max(0.0, 0.35 - u) / 0.35):
                continue
            fy = pt[1] + t * pt[2] * P.get("thick", 1.0) * (1.0 - 0.3 * abs(rng.normal()))
            x, z = _img_to_world(hd, hv, fx, fy)
            loc, nrm, *_ = bvh.ray_cast(Vector((x, -1.0, z)), Vector((0, 1, 0)))
            if loc is None:
                continue
            nrm = np.array(nrm)
            out_dir = np.array([tan2[0], 0.0, -tan2[1]])
            out_dir /= max(np.linalg.norm(out_dir), 1e-9)
            up = np.array([0, 0, 1.0])
            k = u  # 0 at the outer end, 1 at the inner end: inner hairs point up
            dvec = out_dir * (1 - 0.8 * k) * P.get("out", 1.0) + up * (0.25 + 0.9 * k ** 2) * up_k + np.array([0, -P.get("forward", 0.0), 0]) + rng.normal(0, 0.12, 3)
            if not P.get("free"):
                dvec -= nrm * np.dot(dvec, nrm)
            dvec /= max(np.linalg.norm(dvec), 1e-9)
            ln = P.get("len", 0.005) * rng.uniform(0.7, 1.15)
            root = np.array(loc) + nrm * 0.0002
            pts = [root + dvec * ln * (j / (npts - 1)) + nrm * (P.get("arch", 0.0006) * math.sin(math.pi * j / (npts - 1)) + 0.0002 * j / (npts - 1)) for j in range(npts)]
            strands.append(pts)
    arr = np.array(strands, dtype=np.float32)
    cv = bpy.data.hair_curves.new(obname)
    cv.add_curves([npts] * len(arr))
    cv.position_data.foreach_set("vector", arr.reshape(-1))
    rad = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    r0, r1 = P.get("radius", (0.00022, 0.00006))
    rad.data.foreach_set("value", np.tile(np.linspace(r0, r1, npts), len(arr)).astype(np.float32))
    ob = bpy.data.objects.new(obname, cv)
    bpy.context.scene.collection.objects.link(ob)
    m = hair_material({**GROOM, "melanin": P.get("melanin", (0.8, 0.9)), "redness": P.get("redness", 0.55), "roughness": P.get("roughness", 0.35),
                       "colour": P.get("colour"), "colour_gain": P.get("colour_gain", 1.0), "random_colour": 0.12})
    m.name = obname
    cv.materials.append(m)
    bpy.context.view_layer.update()
    mwo = ob.matrix_world.copy()
    ob.parent = hd
    ob.matrix_world = mwo
    print(f"{obname}: {len(arr)} strands")
    return ob


def turtleneck(hd, P: dict, colour: str) -> bpy.types.Object:
    """The grey rib-knit turtleneck the target shows above the scarf: a tube hugging the neck from inside the collar
    to P["top"], flared at the bottom (P["flare_r"]) so it closes the opening left where the donor's head and hair
    were cut away (no jagged rim or dark interior shows). Radii follow the neck per angle, plus P["ease"]."""
    co = _world_co(hd)
    cx, cy = hd.location.x, float(np.median(co[(co[:, 2] > P["top"] - 0.01) & (co[:, 2] < P["top"])][:, 1]))
    na, nr = 96, 14
    th = np.linspace(0, 2 * math.pi, na, endpoint=False)
    zs = np.linspace(P["bottom"], P["top"], nr)
    verts = []
    rings = []
    for z in zs:
        band = co[np.abs(co[:, 2] - z) < 0.003]
        ang = np.arctan2(band[:, 1] - cy, band[:, 0] - cx)
        rad = np.hypot(band[:, 0] - cx, band[:, 1] - cy)
        rings.append(np.array([rad[np.abs((ang - a + math.pi) % (2 * math.pi) - math.pi) < 0.2].max(initial=0.0) for a in th]))
    rings = np.maximum.accumulate(np.array(rings)[::-1], axis=0)[::-1]  # never narrower than the neck above it
    for i, z in enumerate(zs):
        rr = np.maximum(rings[i], 0.045)
        tt = (z - P["bottom"]) / (P["top"] - P["bottom"])
        flare = (1 - tt) ** P.get("flare_pow", 2)
        for a, r0 in zip(th, rr):
            r = max(r0 + P["ease"], (1 - flare) * (r0 + P["ease"]) + flare * P["flare_r"])
            r += P.get("rib", 0.0008) * math.cos(P.get("ribs", 40) * a)
            r += P.get("fold", 0.003) * math.sin(math.pi * tt) ** 2  # a soft fold
            r += P.get("roll", 0.0) * math.exp(-(((tt - P.get("roll_at", 0.85)) / P.get("roll_w", 0.12)) ** 2))  # the rolled-over collar
            verts.append((cx + r * math.cos(a), cy + r * math.sin(a), z))
    faces = [(i * na + j, i * na + (j + 1) % na, (i + 1) * na + (j + 1) % na, (i + 1) * na + j) for i in range(nr - 1) for j in range(na)]
    me = bpy.data.meshes.new("turtleneck")
    me.from_pydata(verts, [], faces)
    for pl in me.polygons:
        pl.use_smooth = True
    ob = bpy.data.objects.new("turtleneck", me)
    bpy.context.scene.collection.objects.link(ob)
    sol = ob.modifiers.new("thick", "SOLIDIFY")
    sol.thickness = 0.003
    k = P.get("colour_scale", 1.0)
    colour = "#%02x%02x%02x" % tuple(round(int(colour.lstrip("#")[i:i + 2], 16) * k) for i in (0, 2, 4))
    m = _mat("turtleneck", colour, 0.85)
    nt = m.node_tree
    wave = nt.nodes.new("ShaderNodeTexWave")
    wave.wave_type = "BANDS"
    wave.bands_direction = "X"
    wave.inputs["Scale"].default_value = 60.0
    bump = nt.nodes.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = 0.35
    nt.links.new(wave.outputs["Fac"], bump.inputs["Height"])
    nt.links.new(bump.outputs["Normal"], nt.nodes["Principled BSDF"].inputs["Normal"])
    me.materials.append(m)
    print(f"turtleneck: {P['bottom']:.3f}..{P['top']:.3f}, colour {colour}")
    return ob


def neck_flare(hd, top: float = 1.372, bottom: float = 1.343, r_to: float = 0.072) -> None:
    """Widen the head's neck stub where it enters the turtleneck so there is no gap or hard ring."""
    co = _world_co(hd)
    m = np.array(hd.matrix_world)
    band = co[(co[:, 2] < top) & (co[:, 2] > top - 0.01)]
    if not len(band):
        return
    cx, cy = band[:, 0].mean(), band[:, 1].mean()
    r0 = np.median(np.hypot(band[:, 0] - cx, band[:, 1] - cy))
    w = np.clip((top - co[:, 2]) / (top - bottom), 0, 1)
    w = w * w * (3 - 2 * w)
    r = np.hypot(co[:, 0] - cx, co[:, 1] - cy)
    r_new = np.minimum(r * (1 + (r_to / max(r0, 1e-4) - 1) * w), np.maximum(r, r_to))
    k = r_new / np.maximum(r, 1e-6)
    co[:, 0] = cx + (co[:, 0] - cx) * k
    co[:, 1] = cy + (co[:, 1] - cy) * k
    inv = np.linalg.inv(m)
    loc = co @ inv[:3, :3].T + inv[:3, 3]
    hd.data.vertices.foreach_set("co", loc.astype(np.float32).ravel())
    hd.data.update()


def hair_shell(recipe: Recipe, hd, sk: Skull, front: int):
    raise NotImplementedError


def preview(src: Path, out: Path, views=((0, "front"), (90, "side"), (35, "threeq")), focus: str = "head", res: int = 640) -> list[Path]:
    """Quick Eevee previews of an assembled .blend (or a GLB) for iterating the groom; not a look-dev render."""
    _clear()
    if src.suffix == ".glb":
        _import(src)
    else:
        with bpy.data.libraries.load(str(src), link=False) as (df, dt):
            dt.objects = list(df.objects)
        for o in dt.objects:
            if o is not None:
                bpy.context.scene.collection.objects.link(o)
    sc = bpy.context.scene
    sc.render.engine = "CYCLES"
    sc.cycles.samples = 24
    sc.cycles.use_denoising = True
    sc.view_settings.view_transform = "AgX"
    try:
        prefs = bpy.context.preferences.addons["cycles"].preferences
        prefs.compute_device_type = "METAL"
        prefs.get_devices()
        for dv in prefs.devices:
            dv.use = True
        sc.cycles.device = "GPU"
    except Exception:
        pass
    sc.render.resolution_x = sc.render.resolution_y = res
    w = bpy.data.worlds.new("w")
    sc.world = w
    w.use_nodes = True
    w.node_tree.nodes["Background"].inputs["Color"].default_value = (0.5, 0.5, 0.5, 1)
    w.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.6
    ld = bpy.data.lights.new("key", "SUN")
    ld.energy = 3.5
    lo = bpy.data.objects.new("key", ld)
    sc.collection.objects.link(lo)
    lo.rotation_euler = (math.radians(50), 0, math.radians(-30))
    bpy.context.view_layer.update()
    pts = []
    for o in sc.objects:
        if o.type == "MESH":
            pts.append(_world_co(o))
    co = np.concatenate(pts)
    if focus == "head":
        hz = co[:, 2].max()
        tgt = Vector((0, 0, 1.49))
        dist, lens = 1.2, 85
    else:
        tgt = Vector((0, 0, (co[:, 2].max() + co[:, 2].min()) / 2))
        dist, lens = 4.0, 50
    cd = bpy.data.cameras.new("c")
    cd.lens = lens
    cam = bpy.data.objects.new("c", cd)
    sc.collection.objects.link(cam)
    sc.camera = cam
    outs = []
    out.mkdir(parents=True, exist_ok=True)
    for deg, name in views:
        a = math.radians(deg)
        cam.location = tgt + Vector((math.sin(a) * dist, -math.cos(a) * dist, 0.03))
        cam.rotation_euler = (tgt - cam.location).to_track_quat("-Z", "Y").to_euler()
        sc.render.filepath = str(out / f"{name}.png")
        with cache.gpu_lock():
            bpy.ops.render.render(write_still=True)
        outs.append(out / f"{name}.png")
    return outs
