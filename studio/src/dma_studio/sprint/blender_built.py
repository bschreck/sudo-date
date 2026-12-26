"""Candidate C (fidelity sprint C): an authored MPFB base human, stylised, dressed and groomed in bpy.

Implements 5:4:7g (and 5:4:7d for MPFB loading). Runs in its own `bpy` process
(`python -m dma_studio.sprint.blender_built <params.json>`): MPFB is loaded from the
vendored source only here, its user data goes under `studio/.cache/mpfb_user`, and the
saved `.blend` holds only plain Blender data (meshes, armature, shape keys, hair curves,
node materials), so it renders anywhere without MPFB.

Order: macro human + MPFB targets -> bake to basis -> own stylisation shape key ->
game-engine rig fitted to the stylised shape -> face-unit expression shape keys ->
helpers removed -> eyes, lashes, brows -> skin paint -> hair -> garments -> save.
"""

from __future__ import annotations

import json
import math
import os
import sys
from pathlib import Path

import bpy  # noqa: I001  (bpy must load before bmesh/mathutils)
import bmesh
import numpy as np
from mathutils import Vector
from mathutils.bvhtree import BVHTree
from mathutils.kdtree import KDTree

STUDIO = Path(__file__).resolve().parents[3]
MPFB_SRC = STUDIO / ".cache" / "vendor" / "mpfb2" / "src"
MPFB_HOME = STUDIO / ".cache" / "mpfb_user"


# --------------------------------------------------------------------------- MPFB


def load_mpfb():
    """Register MPFB from the vendored source, keeping all its files inside the studio cache."""
    import addon_utils

    MPFB_HOME.mkdir(parents=True, exist_ok=True)
    if str(MPFB_SRC) not in sys.path:
        sys.path.insert(0, str(MPFB_SRC))
    o_ext, o_res = bpy.utils.extension_path_user, bpy.utils.resource_path
    bpy.utils.extension_path_user = lambda package, path="", create=False: os.path.join(MPFB_HOME, path)
    bpy.utils.resource_path = lambda t, **k: str(MPFB_HOME) if t == "USER" else o_res(t, **k)
    try:
        bpy.ops.wm.read_factory_settings(use_empty=True)
        addon_utils.enable("mpfb", default_set=True)
    finally:
        bpy.utils.extension_path_user, bpy.utils.resource_path = o_ext, o_res
    from mpfb.services.humanservice import HumanService
    from mpfb.services.locationservice import LocationService
    from mpfb.services.targetservice import TargetService

    return HumanService, TargetService, LocationService


# --------------------------------------------------------------------------- helpers


def srgb(c) -> tuple[float, float, float, float]:
    if isinstance(c, str):
        h = c.lstrip("#")
        c = tuple(int(h[i : i + 2], 16) / 255 for i in (0, 2, 4))
    lin = [x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in c]
    return (lin[0], lin[1], lin[2], 1.0)


def tone(c: str, sat: float = 1.0, val: float = 1.0) -> str:
    """Adjust a palette colour's saturation and value (2D palettes read lighter once lit in 3D)."""
    import colorsys

    h_ = c.lstrip("#")
    r, g, b = (int(h_[i : i + 2], 16) / 255 for i in (0, 2, 4))
    hh, ss, vv = colorsys.rgb_to_hsv(r, g, b)
    r, g, b = colorsys.hsv_to_rgb(hh, min(1.0, ss * sat), min(1.0, vv * val))
    return "#%02x%02x%02x" % (round(r * 255), round(g * 255), round(b * 255))


def smoothstep(a, b, x):
    t = np.clip((x - a) / (b - a), 0.0, 1.0)
    return t * t * (3 - 2 * t)


def mix_coords(obj) -> np.ndarray:
    key = obj.shape_key_add(name="__mix", from_mix=True)
    co = np.empty(len(key.data) * 3)
    key.data.foreach_get("co", co)
    obj.shape_key_remove(key)
    return co.reshape(-1, 3)


def group_index(obj) -> dict[str, np.ndarray]:
    names = {vg.index: vg.name for vg in obj.vertex_groups}
    out: dict[str, list[int]] = {}
    for v in obj.data.vertices:
        for g in v.groups:
            if g.weight > 0:
                out.setdefault(names[g.group], []).append(v.index)
    return {k: np.array(v) for k, v in out.items()}


def edges_of(me) -> np.ndarray:
    e = np.empty(len(me.edges) * 2, dtype=np.int64)
    me.edges.foreach_get("vertices", e)
    return e.reshape(-1, 2)


def laplacian(co: np.ndarray, edges: np.ndarray, w: np.ndarray, iters: int, lam: float = 0.5) -> np.ndarray:
    co = co.copy()
    n = len(co)
    deg = np.bincount(edges.ravel(), minlength=n).astype(float)
    deg[deg == 0] = 1
    for _ in range(iters):
        acc = np.zeros_like(co)
        np.add.at(acc, edges[:, 0], co[edges[:, 1]])
        np.add.at(acc, edges[:, 1], co[edges[:, 0]])
        avg = acc / deg[:, None]
        co += (avg - co) * (lam * w)[:, None]
    return co


def new_material(name: str) -> tuple[bpy.types.Material, bpy.types.NodeTree, bpy.types.Node]:
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    return m, nt, nt.nodes["Principled BSDF"]


def link(nt, a, b):
    nt.links.new(a, b)


def parent_keep(obj, arm, bone: str | None = None):
    bpy.context.view_layer.update()
    mw = obj.matrix_world.copy()
    obj.parent = arm
    if bone:
        obj.parent_type = "BONE"
        obj.parent_bone = bone
    bpy.context.view_layer.update()
    obj.matrix_world = mw


# --------------------------------------------------------------------------- body


TARGETS = {
    # Animated-feature face: big eyes, small simple nose, small soft chin, round cheeks.
    "eyes/l-eye-scale-incr": 1.0, "eyes/r-eye-scale-incr": 1.0,
    "eyes/l-eye-height1-incr": 0.8, "eyes/r-eye-height1-incr": 0.8,
    "eyes/l-eye-height2-incr": 1.0, "eyes/r-eye-height2-incr": 1.0,
    "eyes/l-eye-height3-incr": 0.6, "eyes/r-eye-height3-incr": 0.6,
    "eyes/l-eye-bag-decr": 1.0, "eyes/r-eye-bag-decr": 1.0,
    "nose/nose-scale-horiz-decr": 0.7, "nose/nose-scale-vert-decr": 1.0,
    "nose/nose-scale-depth-decr": 0.9, "nose/nose-volume-decr": 0.8,
    "nose/nose-point-width-decr": 0.6, "nose/nose-hump-decr": 1.0,
    "nose/nose-nostrils-width-decr": 0.6, "nose/nose-point-up": 0.9,
    "nose/nose-width1-decr": 0.5, "nose/nose-width2-decr": 0.5,
    "chin/chin-width-decr": 0.8, "chin/chin-height-decr": 1.0,
    "chin/chin-prominent-decr": 0.4, "chin/chin-bones-decr": 1.0,
    "head/head-round": 0.8, "head/head-invertedtriangular": 0.3, "head/head-age-decr": 1.0,
    "cheek/l-cheek-volume-incr": 0.8, "cheek/r-cheek-volume-incr": 0.8,
    "cheek/l-cheek-bones-decr": 0.6, "cheek/r-cheek-bones-decr": 0.6,
    "mouth/mouth-angles-up": 1.0, "mouth/mouth-scale-horiz-incr": 0.35, "mouth/mouth-lowerlip-volume-decr": 0.4, "mouth/mouth-scale-vert-decr": 0.3,
    "mouth/mouth-scale-depth-decr": 0.8, "mouth/mouth-trans-backward": 0.6,
    "mouth/mouth-upperlip-volume-decr": 0.5, "mouth/mouth-philtrum-volume-decr": 0.5, "mouth/mouth-cupidsbow-incr": 0.5,
    "mouth/mouth-laugh-lines-in": 1.0,
    "forehead/forehead-scale-vert-incr": 0.4, "forehead/forehead-temple-decr": 0.4,
    "neck/measure-neck-circ-decr": 0.4,
    # a gentle closed smile, baked from an MPFB face unit
    "expression/units/caucasian/mouth-corner-puller": 0.6,
    
}


def stylise(co: np.ndarray, g: dict, edges: np.ndarray, p: dict) -> np.ndarray:
    """Own proportional sculpt on top of the MPFB targets: eye sockets, head, face planes."""
    out = co.copy()
    body = np.zeros(len(co), bool)
    body[g["body"]] = True
    # 1. Eye sockets (and the eye helpers) scaled about each eyeball centre.
    k = p["eye_socket_scale"] - 1.0
    for side in ("l", "r"):
        c = co[g[f"helper-{side}-eye"]].mean(0)
        d = np.linalg.norm(out - c, axis=1)
        w = 1.0 - smoothstep(0.014, 0.06, d)
        # widen and heighten the opening without pushing the lids forward (no puffy rings)
        out = c + (out - c) * (1.0 + np.outer(k * w, [1.0, 0.15, 1.0]))
    # 1b. Full round cheek apples, pushed out from the head axis.
    for side in ("l", "r"):
        c = co[g[f"helper-{side}-eye"]].mean(0)
        apple = c + np.array([0.008 * (1 if side == "l" else -1), -0.012, -0.032])
        axis = np.array([0.0, c[1] + 0.06, apple[2]])
        d = np.linalg.norm(out - apple, axis=1)
        wgt = p["cheek_push"] * np.exp(-((d / 0.02) ** 2)) * body
        rad = out - axis
        rad /= np.linalg.norm(rad, axis=1)[:, None] + 1e-9
        out = out + rad * wgt[:, None]
    # 2. Larger head: everything above the neck, scaled about the neck joint.
    neck = co[g["joint-neck"]].mean(0)
    chin_z = co[g["joint-jaw"]].mean(0)[2]
    w = smoothstep(neck[2] - 0.04, chin_z - 0.005, out[:, 2])
    out = neck + (out - neck) * (1.0 + (p["head_scale"] - 1.0) * w)[:, None]
    # 3. Softer face planes: Laplacian smoothing on the front of the face, eyes and lips kept.
    face_c = co[g["joint-mouth"]].mean(0) * 0.5 + co[g["helper-l-eye"]].mean(0) * 0.5
    face_c[0] = 0.0
    dd = np.linalg.norm((out - face_c) * np.array([1.0, 0.6, 1.0]), axis=1)
    w = (1.0 - smoothstep(0.05, 0.11, dd)) * body
    for side in ("l", "r"):
        c = co[g[f"helper-{side}-eye"]].mean(0)
        w *= smoothstep(0.019 * p["eye_socket_scale"], 0.026 * p["eye_socket_scale"], np.linalg.norm(out - c, axis=1))
    lips = np.zeros(len(co))
    lips[g["lips"]] = 1.0
    w *= 1.0 - 0.8 * lips
    sm = laplacian(out, edges, w * p["face_soften"], iters=8)
    # keep volume: push smoothed points back out along the displacement's mean shrink
    out = sm
    return out


def build_body(HumanService, TargetService, LocationService, p: dict):
    h = HumanService.create_human(macro_detail_dict=p["macros"])
    troot = LocationService.get_mpfb_data("targets")
    for rel, wgt in TARGETS.items():
        f = os.path.join(troot, rel + ".target.gz")
        if os.path.exists(f):
            TargetService.load_target(h, f, weight=wgt * p["target_strength"])
        else:
            print("built: missing target", rel)
    co_real = mix_coords(h)
    # Bake MPFB's macros and targets into the basis: the realistic MPFB human.
    h.shape_key_clear()
    h.data.vertices.foreach_set("co", co_real.ravel())
    h.data.update()
    g = group_index(h)
    edges = edges_of(h.data)
    co_sty = stylise(co_real, g, edges, p)
    h.shape_key_add(name="Basis", from_mix=False)
    k = h.shape_key_add(name="dma_stylise", from_mix=False)
    k.data.foreach_set("co", co_sty.ravel())
    k.value = 1.0
    k.slider_max = 1.5
    arm = HumanService.add_builtin_rig(h, p["rig"])
    # Face-unit expression targets bundled with MPFB, as shape keys at zero.
    units = Path(troot) / "expression" / "units" / "caucasian"
    for f in sorted(units.glob("*.target.gz")):
        TargetService.load_target(h, str(f), weight=0.0, name="expr_" + f.name.split(".")[0])
    return h, arm, g, co_sty


def strip_helpers(h, g):
    """Delete helper geometry (bmesh keeps shape keys and weights), drop the mask modifier."""
    keep = np.zeros(len(h.data.vertices), bool)
    keep[g["body"]] = True
    bm = bmesh.new()
    bm.from_mesh(h.data)
    bm.verts.ensure_lookup_table()
    bmesh.ops.delete(bm, geom=[v for v in bm.verts if not keep[v.index]], context="VERTS")
    bm.to_mesh(h.data)
    bm.free()
    for m in list(h.modifiers):
        if m.type == "MASK":
            h.modifiers.remove(m)
    for vg in list(h.vertex_groups):
        if vg.name.startswith(("helper-", "joint-")) or vg.name in ("HelperGeometry", "JointCubes"):
            h.vertex_groups.remove(vg)
    return np.flatnonzero(keep)  # old index of each new vertex


class Surface:
    """The stylised rest body: coordinates, normals, BVH, groups."""

    def __init__(self, h):
        self.co = mix_coords(h)
        me = h.data.copy()
        me.vertices.foreach_set("co", self.co.ravel())
        me.update()
        n = np.empty(len(me.vertices) * 3)
        me.vertex_normals.foreach_get("vector", n)
        self.n = n.reshape(-1, 3)
        self.polys = [tuple(p.vertices) for p in me.polygons]
        self.edges = edges_of(me)
        self.bvh = BVHTree.FromPolygons([Vector(c) for c in self.co], self.polys)
        self.g = group_index(h)
        self.me = me
        self.kd = KDTree(len(self.co))
        for i, c in enumerate(self.co):
            self.kd.insert(c, i)
        self.kd.balance()

    def boundary_loops(self) -> list[np.ndarray]:
        cnt: dict[tuple[int, int], int] = {}
        for poly in self.polys:
            for a, b in zip(poly, poly[1:] + poly[:1]):
                e = (min(a, b), max(a, b))
                cnt[e] = cnt.get(e, 0) + 1
        adj: dict[int, list[int]] = {}
        for (a, b), c in cnt.items():
            if c == 1:
                adj.setdefault(a, []).append(b)
                adj.setdefault(b, []).append(a)
        seen, loops = set(), []
        for s in adj:
            if s in seen:
                continue
            loop, cur, prev = [s], s, None
            seen.add(s)
            while True:
                nxt = [x for x in adj[cur] if x != prev and x not in seen]
                if not nxt:
                    break
                prev, cur = cur, nxt[0]
                seen.add(cur)
                loop.append(cur)
            loops.append(np.array(loop))
        return loops


# --------------------------------------------------------------------------- face parts


def eye_material(p: dict) -> bpy.types.Material:
    m, nt, bsdf = new_material("dma_eye")
    N = nt.nodes
    tc = N.new("ShaderNodeTexCoord")
    sep = N.new("ShaderNodeSeparateXYZ")
    link(nt, tc.outputs["Object"], sep.inputs[0])
    # The iris is recessed (flattened), so measure it by the radius from the gaze axis:
    # gz = sqrt(1 - x^2 - y^2) equals the cosine of the angle on the unflattened sphere.
    flat = N.new("ShaderNodeVectorMath")
    flat.operation = "MULTIPLY"
    flat.inputs[1].default_value = (1.0, 1.0, 0.0)
    link(nt, tc.outputs["Object"], flat.inputs[0])
    dot = N.new("ShaderNodeVectorMath")
    dot.operation = "DOT_PRODUCT"
    link(nt, flat.outputs[0], dot.inputs[0])
    link(nt, flat.outputs[0], dot.inputs[1])
    one_minus = N.new("ShaderNodeMath")
    one_minus.operation = "SUBTRACT"
    one_minus.inputs[0].default_value = 1.0
    link(nt, dot.outputs["Value"], one_minus.inputs[1])
    gz = N.new("ShaderNodeMath")
    gz.operation = "SQRT"
    link(nt, one_minus.outputs[0], gz.inputs[0])
    gz_out = gz.outputs[0]
    # t = cos of the angle from the gaze axis (+Z local on a unit sphere).
    iris_cos, pupil_cos = math.cos(p["iris_angle"]), math.cos(p["pupil_angle"])

    def ramp(stops):
        r = N.new("ShaderNodeValToRGB")
        cr = r.color_ramp
        cr.elements[0].position, cr.elements[0].color = stops[0]
        cr.elements[1].position, cr.elements[1].color = stops[-1]
        for pos, col in stops[1:-1]:
            e = cr.elements.new(pos)
            e.color = col
        return r

    iris = srgb(p["iris_color"])
    dark = tuple(c * 0.12 for c in iris[:3]) + (1,)
    light = tuple(min(1, c * 1.7) for c in iris[:3]) + (1,)
    sclera = srgb("#efe6dc")
    # radial position inside iris: 0 at pupil edge -> 1 at limbus
    mr = N.new("ShaderNodeMapRange")
    mr.inputs["From Min"].default_value = pupil_cos
    mr.inputs["From Max"].default_value = iris_cos
    link(nt, gz_out, mr.inputs["Value"])
    noise = N.new("ShaderNodeTexNoise")
    noise.inputs["Scale"].default_value = 18.0
    noise.inputs["Detail"].default_value = 6.0
    # radial streaks: noise on (angle, r) via object coords stretched along the radius
    mapping = N.new("ShaderNodeMapping")
    mapping.inputs["Scale"].default_value = (6.0, 6.0, 0.5)
    link(nt, tc.outputs["Object"], mapping.inputs["Vector"])
    link(nt, mapping.outputs["Vector"], noise.inputs["Vector"])
    ir = ramp([(0.0, light), (0.35, iris), (0.85, iris), (1.0, dark)])
    link(nt, mr.outputs["Result"], ir.inputs["Fac"])
    streak = N.new("ShaderNodeMixRGB")
    streak.blend_type = "OVERLAY"
    streak.inputs["Fac"].default_value = 0.45
    link(nt, ir.outputs["Color"], streak.inputs[1])
    link(nt, noise.outputs["Color"], streak.inputs[2])
    # masks
    m_iris = N.new("ShaderNodeMapRange")
    m_iris.inputs["From Min"].default_value = iris_cos - 0.015
    m_iris.inputs["From Max"].default_value = iris_cos + 0.01
    link(nt, gz_out, m_iris.inputs["Value"])
    m_pup = N.new("ShaderNodeMapRange")
    m_pup.inputs["From Min"].default_value = pupil_cos - 0.004
    m_pup.inputs["From Max"].default_value = pupil_cos + 0.002
    link(nt, gz_out, m_pup.inputs["Value"])
    # sclera with a faint warm falloff toward the back
    scl = ramp([(0.0, srgb("#d8b8a8")), (0.6, sclera), (1.0, sclera)])
    mr2 = N.new("ShaderNodeMapRange")
    mr2.inputs["From Min"].default_value = -0.2
    mr2.inputs["From Max"].default_value = 0.8
    link(nt, sep.outputs["Z"], mr2.inputs["Value"])
    link(nt, mr2.outputs["Result"], scl.inputs["Fac"])
    a = N.new("ShaderNodeMixRGB")
    link(nt, m_iris.outputs["Result"], a.inputs["Fac"])
    link(nt, scl.outputs["Color"], a.inputs[1])
    link(nt, streak.outputs["Color"], a.inputs[2])
    b = N.new("ShaderNodeMixRGB")
    link(nt, m_pup.outputs["Result"], b.inputs["Fac"])
    link(nt, a.outputs["Color"], b.inputs[1])
    b.inputs[2].default_value = (0.005, 0.004, 0.004, 1)
    link(nt, b.outputs["Color"], bsdf.inputs["Base Color"])
    bsdf.inputs["Roughness"].default_value = 0.35
    bsdf.inputs["Subsurface Weight"].default_value = 0.1
    return m


def cornea_material() -> bpy.types.Material:
    m, nt, bsdf = new_material("dma_cornea")
    bsdf.inputs["Base Color"].default_value = (1, 1, 1, 1)
    bsdf.inputs["Roughness"].default_value = 0.0
    bsdf.inputs["Transmission Weight"].default_value = 1.0
    bsdf.inputs["IOR"].default_value = 1.376
    return m


def add_eyes(S: Surface, eye_centres, arm, p: dict):
    eye_m, cor_m = eye_material(p), cornea_material()
    objs = []
    iris_cos = math.cos(p["iris_angle"])
    for side, (c, r) in eye_centres.items():
        r *= p["eyeball_fit"]
        for kind in ("eye", "cornea"):
            bm = bmesh.new()
            bmesh.ops.create_uvsphere(bm, u_segments=64, v_segments=48, radius=1.0)
            for v in bm.verts:
                z = v.co.z
                if kind == "eye" and z > iris_cos:
                    # recess the iris to a shallow plane behind the cornea
                    v.co.z = iris_cos + (z - iris_cos) * 0.25
                if kind == "cornea":
                    v.co *= 1.02
                    if z > 0.6:
                        v.co.z += 0.09 * ((z - 0.6) / 0.4) ** 2
            me = bpy.data.meshes.new(f"{kind}_{side}")
            bm.to_mesh(me)
            bm.free()
            for poly in me.polygons:
                poly.use_smooth = True
            ob = bpy.data.objects.new(f"ada_{kind}_{side}", me)
            bpy.context.scene.collection.objects.link(ob)
            ob.location = Vector(c)
            ob.scale = (r, r, r)
            ob.rotation_euler = (math.radians(90), 0, math.radians(p["eye_turn_deg"] * (1 if side == "l" else -1)))
            ob.data.materials.append(eye_m if kind == "eye" else cor_m)
            if kind == "cornea":
                ob.visible_shadow = False
            parent_keep(ob, arm, "head")
            objs.append(ob)
    return objs


def curves_object(name: str, strands: list[np.ndarray], radius_root: float, radius_tip: float, mat) -> bpy.types.Object:
    cv = bpy.data.hair_curves.new(name)
    sizes = [len(s) for s in strands]
    cv.add_curves(sizes)
    pos = np.concatenate(strands).astype(np.float32)
    cv.attributes["position"].data.foreach_set("vector", pos.ravel())
    rad = np.concatenate([np.linspace(radius_root, radius_tip, n) for n in sizes]).astype(np.float32)
    ra = cv.attributes.get("radius") or cv.attributes.new("radius", "FLOAT", "POINT")
    ra.data.foreach_set("value", rad)
    cv.materials.append(mat)
    ob = bpy.data.objects.new(name, cv)
    bpy.context.scene.collection.objects.link(ob)
    return ob


def hair_material(name: str, color: str, rough: float = 0.55, coat: float = 0.0) -> bpy.types.Material:
    m = bpy.data.materials.new(name)
    m.use_nodes = True
    nt = m.node_tree
    for n in list(nt.nodes):
        if n.type != "OUTPUT_MATERIAL":
            nt.nodes.remove(n)
    hb = nt.nodes.new("ShaderNodeBsdfHairPrincipled")
    hb.parametrization = "COLOR"
    hb.inputs["Color"].default_value = srgb(color)
    hb.inputs["Roughness"].default_value = rough
    hb.inputs["Radial Roughness"].default_value = 0.7
    hb.inputs["Coat"].default_value = coat
    # strand-to-strand colour variation keeps the bob from reading as one flat helmet
    info = nt.nodes.new("ShaderNodeHairInfo")
    ramp = nt.nodes.new("ShaderNodeValToRGB")
    base = srgb(color)
    ramp.color_ramp.elements[0].color = tuple(c * 0.75 for c in base[:3]) + (1,)
    ramp.color_ramp.elements[1].color = tuple(min(1, c * 1.2) for c in base[:3]) + (1,)
    link(nt, info.outputs["Random"], ramp.inputs["Fac"])
    link(nt, ramp.outputs["Color"], hb.inputs["Color"])
    link(nt, hb.outputs[0], nt.nodes["Material Output"].inputs["Surface"])
    return m


def flat_material(name: str, color: str, rough: float) -> bpy.types.Material:
    m, nt, bsdf = new_material(name)
    bsdf.inputs["Base Color"].default_value = srgb(color)
    bsdf.inputs["Roughness"].default_value = rough
    return m


def lid_edges(S: Surface, eye_centres, lash_helpers) -> dict[str, tuple[np.ndarray, None]]:
    """Upper-lid rim of each eye, ordered inner -> outer corner, from MPFB's eyelash helper.

    The base mesh is watertight (eye sockets are pockets), so the rim is the root row of the
    upper eyelash helper strip: per angular bin around the eye, the helper vertex nearest the eye.
    """
    out = {}
    for side, (c, r) in eye_centres.items():
        P = max(lash_helpers[side], key=lambda Q: Q[:, 2].mean())  # upper strip
        sx = 1 if side == "l" else -1
        ang = np.arctan2(P[:, 2] - c[2], (P[:, 0] - c[0]) * sx)
        d = np.linalg.norm(P - c, axis=1)
        bins = np.linspace(ang.min(), ang.max(), 24)
        rim = []
        for a0, a1 in zip(bins[:-1], bins[1:]):
            m = (ang >= a0) & (ang <= a1)
            if m.any():
                rim.append(P[m][d[m].argmin()])
        rim = np.array(rim)[::-1]  # inner (angle ~pi) -> outer (angle ~0)
        snapped = np.array([np.array(S.bvh.find_nearest(Vector(q))[0]) for q in rim])
        out[side] = (snapped, None)
    return out


def add_lashes(S: Surface, eye_centres, lids, arm, p: dict):
    rng = np.random.default_rng(3)
    strands = []
    for side, (c, r) in eye_centres.items():
        rim = lids[side][0]
        # densify along the rim
        seg = np.linalg.norm(np.diff(rim, axis=0), axis=1)
        s = np.concatenate([[0], np.cumsum(seg)])
        n = 34
        ts = np.linspace(0.08, 1.0, n) * s[-1]
        pts = np.stack([np.interp(ts, s, rim[:, i]) for i in range(3)], 1)
        for i, q in enumerate(pts):
            u = i / (n - 1)
            out = q - c
            out /= np.linalg.norm(out)
            fwd = np.array([0, -1.0, 0])
            L = p["lash_len"] * (0.55 + 0.75 * u**1.5) * (0.9 + 0.2 * rng.random())
            lateral = np.array([1.0 if side == "l" else -1.0, 0, 0]) * (0.9 * u**2)
            d0 = out * 0.25 + fwd * 0.9 + lateral * 0.5
            d0 /= np.linalg.norm(d0)
            curl = np.array([0, 0.0, 1.0])
            pts_s = [q + out * 0.0004 + fwd * 0.0006]
            d = d0
            for k in range(5):
                d = d + (curl * (0.12 + 0.1 * k) + lateral * 0.1)
                d /= np.linalg.norm(d)
                pts_s.append(pts_s[-1] + d * L / 5)
            strands.append(np.array(pts_s))
    ob = curves_object("ada_lashes", strands, p["lash_radius"], p["lash_radius"] * 0.4, flat_material("dma_lash", "#140c08", 0.5))
    parent_keep(ob, arm, "head")
    return ob


def project_front(S: Surface, x, z, y0=-0.4):
    hit = S.bvh.ray_cast(Vector((x, y0, z)), Vector((0, 1, 0)))
    return (np.array(hit[0]), np.array(hit[1])) if hit[0] is not None else (None, None)


def add_brows(S: Surface, eye_centres, arm, p: dict):
    rng = np.random.default_rng(5)
    strands = []
    brow_pts = {}
    for side, (c, r) in eye_centres.items():
        sx = 1 if side == "l" else -1
        pts = []
        for k in range(p["brow_hairs"]):
            u = rng.random() ** 0.85  # 0 inner .. 1 tail
            x = sx * (0.010 + u * (abs(c[0]) + 0.034 - 0.010))
            arch = p["brow_lift"] + 0.008 * math.sin(math.pi * min(1.0, u * 1.25)) - 0.006 * max(0.0, u - 0.75) / 0.25
            thick = 0.0055 * (1.0 - 0.6 * u)
            z = c[2] + arch + (rng.random() - 0.5) * thick
            q, nrm = project_front(S, x, z)
            if q is None:
                continue
            pts.append(q)
            dirv = np.array([sx * (0.6 + 0.4 * u), 0, 0.55 * (1 - u) - 0.15 * u])
            dirv -= nrm * dirv.dot(nrm)
            dirv /= np.linalg.norm(dirv)
            L = 0.0055 + 0.002 * rng.random()
            s = [q + nrm * 0.0003, q + dirv * L * 0.5 + nrm * 0.0011, q + dirv * L + nrm * 0.0013]
            strands.append(np.array(s))
        brow_pts[side] = np.array(pts)
    ob = curves_object("ada_brows", strands, p["brow_radius"], p["brow_radius"] * 0.5, hair_material("dma_brow", p["brow_color"], 0.45, 0.0))
    parent_keep(ob, arm, "head")
    return ob, brow_pts


# --------------------------------------------------------------------------- skin


def paint_skin(h, S: Surface, eye_centres, lids, brow_pts, p: dict):
    co = S.co
    n = len(co)
    col = np.tile(np.array(srgb(p["skin"])), (n, 1))

    def blend(mask, rgb):
        mask = np.clip(mask, 0, 1)[:, None]
        c = np.array(srgb(rgb))
        col[:] = col * (1 - mask) + c * mask

    # lips, softened at the edge
    lips = np.zeros(n)
    lips[S.g["lips"]] = 1.0
    lips = laplacian(lips[:, None].repeat(3, 1), S.edges, np.ones(n), 1)[:, 0]
    blend(lips, p["lip"])
    # cheek blush
    for side, (c, r) in eye_centres.items():
        bc = np.array([c[0] * 1.35, c[1] - 0.005, c[2] - 0.033])
        d = np.linalg.norm((co - bc) * np.array([1, 0.5, 1.2]), axis=1)
        blend(0.6 * np.exp(-((d / 0.026) ** 2)) * (co[:, 1] < c[1] + 0.02), p["blush"])
    # warm socket shading round each eye (stylised films paint this in)
    for side, (c, r) in eye_centres.items():
        d = np.linalg.norm(co - c, axis=1)
        ring = smoothstep(r * 0.9, r * 1.25, d) * (1 - smoothstep(r * 1.45, r * 2.1, d)) * (co[:, 1] < c[1] + 0.01)
        blend(0.35 * ring, "#c98a72")
    # soft eyeliner / lash-line shadow along the upper lid
    for side, (rim, loop) in lids.items():
        kd = KDTree(len(rim))
        for i, q in enumerate(rim):
            kd.insert(q, i)
        kd.balance()
        c = eye_centres[side][0]
        near = np.flatnonzero(np.linalg.norm(co - c, axis=1) < 0.05)
        for i in near:
            _, _, d = kd.find(co[i])
            if co[i][2] > c[2] - 0.002:
                blend_one = 0.8 * math.exp(-((d / 0.0024) ** 2))
                col[i] = col[i] * (1 - blend_one) + np.array(srgb("#3a2218")) * blend_one
    # brow tint under the brow hairs
    for side, pts in brow_pts.items():
        if len(pts) == 0:
            continue
        kd = KDTree(len(pts))
        for i, q in enumerate(pts):
            kd.insert(q, i)
        kd.balance()
        near = np.flatnonzero(np.linalg.norm(co - pts.mean(0), axis=1) < 0.045)
        for i in near:
            _, _, d = kd.find(co[i])
            a = 0.55 * math.exp(-((d / 0.0022) ** 2))
            col[i] = col[i] * (1 - a) + np.array(srgb(p["brow_color"])) * a
    # scalp under the hair
    scalp = np.zeros(n)
    scalp[S.g["scalp"]] = 1.0
    scalp = laplacian(scalp[:, None].repeat(3, 1), S.edges, np.ones(n), 3)[:, 0]
    blend(scalp * 0.95, p["hair_color"])
    attr = h.data.color_attributes.new("dma_paint", "FLOAT_COLOR", "POINT")
    attr.data.foreach_set("color", col.ravel())


def skin_material(p: dict) -> bpy.types.Material:
    m, nt, bsdf = new_material("dma_skin")
    a = nt.nodes.new("ShaderNodeAttribute")
    a.attribute_name = "dma_paint"
    link(nt, a.outputs["Color"], bsdf.inputs["Base Color"])
    bsdf.inputs["Subsurface Weight"].default_value = 0.35
    bsdf.inputs["Subsurface Radius"].default_value = (1.0, 0.42, 0.25)
    bsdf.inputs["Subsurface Scale"].default_value = 0.012
    bsdf.inputs["Roughness"].default_value = 0.48
    bsdf.inputs["Specular IOR Level"].default_value = 0.38
    bsdf.inputs["Coat Weight"].default_value = 0.04
    return m


def cloth_material(name: str, color: str, rough: float, sheen: float, bump_scale: float, bump_strength: float, pattern: str = "noise", sheen_tint=None) -> bpy.types.Material:
    m, nt, bsdf = new_material(name)
    N = nt.nodes
    base = srgb(color)
    bsdf.inputs["Roughness"].default_value = rough
    bsdf.inputs["Sheen Weight"].default_value = sheen
    bsdf.inputs["Sheen Roughness"].default_value = 0.5
    bsdf.inputs["Sheen Tint"].default_value = srgb(sheen_tint or "#ffffff")
    bsdf.inputs["Specular IOR Level"].default_value = 0.3
    tc = N.new("ShaderNodeTexCoord")
    if pattern == "rib":
        tex = N.new("ShaderNodeTexWave")
        tex.wave_type = "BANDS"
        tex.bands_direction = "Z"
        tex.inputs["Scale"].default_value = bump_scale
        tex.inputs["Distortion"].default_value = 2.0
        out = tex.outputs["Fac"]
    elif pattern == "fleece":
        tex = N.new("ShaderNodeTexVoronoi")
        tex.inputs["Scale"].default_value = bump_scale
        out = tex.outputs["Distance"]
    else:
        tex = N.new("ShaderNodeTexNoise")
        tex.inputs["Scale"].default_value = bump_scale
        tex.inputs["Detail"].default_value = 8.0
        out = tex.outputs["Fac"]
    link(nt, tc.outputs["Object"], tex.inputs["Vector"])
    bump = N.new("ShaderNodeBump")
    bump.inputs["Strength"].default_value = bump_strength
    bump.inputs["Distance"].default_value = 0.002
    link(nt, out, bump.inputs["Height"])
    link(nt, bump.outputs["Normal"], bsdf.inputs["Normal"])
    # slight value variation from the same pattern
    mul = N.new("ShaderNodeMixRGB")
    mul.blend_type = "MULTIPLY"
    mul.inputs["Fac"].default_value = 0.25
    mul.inputs[1].default_value = base
    link(nt, out, mul.inputs[2])
    link(nt, mul.outputs["Color"], bsdf.inputs["Base Color"])
    return m


# --------------------------------------------------------------------------- hair


def groom_hair(S: Surface, arm, p: dict):
    """Procedural wavy side-parted bob.

    Guides start at every scalp vertex and are marched over the head (pushed out of the body
    to a growing offset, kept inside an elliptical bob silhouette, steered away from the part
    and out of the face); they get coherent S-waves and a turned-under end; children clump
    round them without twisting.
    """
    rng = np.random.default_rng(p["seed"])
    co = S.co
    scalp = S.g["scalp"]
    sc = co[scalp]
    top, zlow = sc[:, 2].max(), sc[:, 2].min()
    cy = (sc[:, 1].max() + sc[:, 1].min()) / 2
    w = np.abs(sc[:, 0]).max()
    dy = (sc[:, 1].max() - sc[:, 1].min()) / 2
    eye_z = p["_eye_z"]
    end_z = p["_chin_z"] + p["bob_end"]
    part_x = p["part_x"]
    vol = p["hair_volume"]

    def silhouette(z):
        # bob outline: widest around the cheekbones, a little narrower at the turned-under ends
        k = np.interp(z, [end_z - 0.02, end_z + 0.03, eye_z - 0.02, eye_z + 0.04, top], [1.18, 1.3, 1.42, 1.38, 1.3])
        return w * k * p["bob_width"], dy * k * 1.05

    def clamp(q):
        rx, ry = silhouette(q[2])
        e = ((q[0]) / rx) ** 2 + ((q[1] - cy) / ry) ** 2
        if e > 1.0:
            f = 1.0 / math.sqrt(e)
            q = np.array([q[0] * f, cy + (q[1] - cy) * f, q[2]])
        return q

    def push_out(q, off):
        loc, nrm, _, _ = S.bvh.find_nearest(Vector(q))
        loc, nrm = np.array(loc), np.array(nrm)
        s_ = (q - loc).dot(nrm)
        return q + nrm * (off - s_) if s_ < off else q

    def march(root, nrm, off_max):
        side = 1.0 if root[0] >= part_x else -1.0
        front = root[1] < cy - dy * 0.55
        lat = np.array([side, 0, 0])
        d = lat * 0.8 + np.array([0, 0.3, -0.2])
        if front:  # fringe: sweep across the forehead away from the part
            d = lat * 1.0 + np.array([0, -0.15, -0.3])
        near_part = 0.6 * max(0.0, 1.0 - abs(root[0] - part_x) / 0.02) * (root[2] > top - 0.05) * (root[1] < cy)
        d = d - nrm * d.dot(nrm) * 0.9 + nrm * 0.6 * near_part
        d /= np.linalg.norm(d)
        q = root + nrm * 0.002
        pts = [q]
        step, travelled, length = 0.01, 0.0, 0.42
        while travelled < length:
            t = travelled / length
            grav = np.array([0, 0, -1.0]) * (0.5 + 1.6 * t)
            if q[2] < eye_z + 0.06 and q[1] < cy - 0.01:  # out of the face, above the brows
                inside = abs(q[0]) < w * 0.95
                grav += np.array([np.sign(q[0] + 1e-6) * (1.6 if inside else 0.3), 0.7, 0.9 if inside else 0.0])
            d = d + grav * 0.3
            d /= np.linalg.norm(d)
            off = 0.004 + off_max * (0.2 + 0.8 * float(smoothstep(0.0, 0.45, t)))
            q = clamp(push_out(q + d * step, off))
            pts.append(q)
            travelled += step
            if q[2] < end_z and t > 0.2:
                break
        return np.array(pts)

    K = 28

    def resample(g):
        seg = np.linalg.norm(np.diff(g, axis=0), axis=1)
        s_ = np.concatenate([[0], np.cumsum(seg)])
        if s_[-1] < 0.02:
            return None
        ts = np.linspace(0, s_[-1], K)
        return np.stack([np.interp(ts, s_, g[:, i]) for i in range(3)], 1)

    guides = []
    for i in scalp:
        root, nrm = co[i], S.n[i]
        layer = np.clip((root[2] - zlow) / (top - zlow), 0, 1)
        r = resample(march(root, nrm, vol * (0.3 + 0.7 * layer)))
        if r is None:
            continue
        tang = np.gradient(r, axis=0)
        tang /= np.linalg.norm(tang, axis=1)[:, None] + 1e-9
        radial = r - np.array([0.0, cy, 0.0])
        radial[:, 2] = 0
        radial /= np.linalg.norm(radial, axis=1)[:, None] + 1e-9
        side = np.cross(tang, radial)
        side /= np.linalg.norm(side, axis=1)[:, None] + 1e-9
        L = np.concatenate([[0], np.cumsum(np.linalg.norm(np.diff(r, axis=0), axis=1))])
        t = L / max(L[-1], 1e-6)
        # neighbouring locks wave together (phase from the root position)
        ph = 40.0 * root[0] + 25.0 * root[1] + rng.normal(0, 0.6)
        amp = p["wave_amp"] * smoothstep(0.12, 0.45, t)
        arg = L / p["wave_len"] * 2 * math.pi + ph
        r = r + side * (amp * np.sin(arg))[:, None] + radial * (0.6 * amp * np.cos(arg))[:, None]
        curl = smoothstep(0.78, 1.0, t)
        r = r - radial * (p["end_curl"] * curl)[:, None] + np.array([0, 0, 1.0]) * (0.6 * p["end_curl"] * curl ** 2)[:, None]
        guides.append(r)

    strands = []
    per = max(1, p["hair_strands"] // len(guides))
    t = np.linspace(0, 1, K)
    clump = 1.0 - p["clump"] * smoothstep(0.05, 0.85, t)
    for g in guides:
        tang = np.gradient(g, axis=0)
        tang /= np.linalg.norm(tang, axis=1)[:, None] + 1e-9
        for _ in range(per):
            u = rng.normal(size=3)
            off = u[None, :] - tang * (tang @ u)[:, None]
            off /= np.linalg.norm(off, axis=1)[:, None] + 1e-9
            rad = p["clump_radius"] * math.sqrt(rng.random())
            s_ = g + off * (rad * clump)[:, None] + rng.normal(0, p["frizz"], (K, 3)) * t[:, None] ** 2
            strands.append(s_[: K - int(rng.integers(0, 4))])
    out = []
    for s_ in strands:
        for i in range(0, len(s_), 4):
            loc, nrm, _, _ = S.bvh.find_nearest(Vector(s_[i]))
            dd = (s_[i] - np.array(loc)).dot(np.array(nrm))
            if dd < 0.002:
                s_[i:i + 4] += np.array(nrm) * (0.002 - dd)
        out.append(s_)
    ob = curves_object("ada_hair", out, p["hair_radius"], p["hair_radius"] * 0.45, hair_material("dma_hair", p["hair_color"]))
    parent_keep(ob, arm, "head")
    return ob


# --------------------------------------------------------------------------- garments


def copy_weights(dst, src_obj, src_idx: np.ndarray):
    """Give each garment vertex the deform weights of its source body vertex."""
    names = {vg.index: vg.name for vg in src_obj.vertex_groups}
    for vg in src_obj.vertex_groups:
        if vg.name not in dst.vertex_groups:
            dst.vertex_groups.new(name=vg.name)
    sv = src_obj.data.vertices
    for i, si in enumerate(src_idx):
        for g in sv[int(si)].groups:
            if g.weight > 0.001:
                dst.vertex_groups[names[g.group]].add([i], g.weight, "REPLACE")


def shell(name: str, S: Surface, h, arm, sel: np.ndarray, offset, mat, thickness=0.004, smooth=0, subdiv=1, presmooth=0) -> bpy.types.Object | None:
    """An offset shell of the body faces whose vertices are all selected."""
    sel = np.asarray(sel, bool)
    polys = [pl for pl in S.polys if all(sel[v] for v in pl)]
    used = sorted({v for pl in polys for v in pl})
    if not used:
        return None
    remap = {v: i for i, v in enumerate(used)}
    used = np.array(used)
    off = offset(used) if callable(offset) else np.full(len(used), offset)
    verts = S.co[used] + S.n[used] * off[:, None]
    if presmooth:  # melt anatomy (toes, knuckles) out of the shell, open edges held
        fl = [tuple(remap[v] for v in pl) for pl in polys]
        cnt: dict[tuple[int, int], int] = {}
        for pl in fl:
            for a, b in zip(pl, pl[1:] + pl[:1]):
                cnt[(min(a, b), max(a, b))] = cnt.get((min(a, b), max(a, b)), 0) + 1
        ed = np.array(list(cnt))
        wt = np.ones(len(verts))
        wt[[v for e, c in cnt.items() if c == 1 for v in e]] = 0.0
        verts = laplacian(verts, ed, wt, presmooth)
        for i, v in enumerate(verts):  # then shrink-wrap from outside: never inside the body
            loc, nrm, _, _ = S.bvh.find_nearest(Vector(v))
            dd = (v - np.array(loc)).dot(np.array(nrm))
            if dd < off[i] * 0.7:
                verts[i] = v + np.array(nrm) * (off[i] * 0.7 - dd)
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(v) for v in verts], [], [tuple(remap[v] for v in pl) for pl in polys])
    for pl in me.polygons:
        pl.use_smooth = True
    me.materials.append(mat)
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    copy_weights(ob, h, used)
    ob.parent = arm
    am = ob.modifiers.new("Armature", "ARMATURE")
    am.object = arm
    if smooth:
        sm = ob.modifiers.new("Smooth", "SMOOTH")
        sm.factor, sm.iterations = 0.8, smooth
    so = ob.modifiers.new("Solidify", "SOLIDIFY")
    so.thickness, so.offset = thickness, 1.0
    ss = ob.modifiers.new("Subsurf", "SUBSURF")
    ss.levels, ss.render_levels = subdiv, subdiv + 1
    return ob


def tube(name: str, path: np.ndarray, radius, mat, arm, h, S: Surface, flat=1.0, segs=20, normals=None) -> bpy.types.Object:
    """A tube swept along path (radius per point), weighted like the nearest body vertex.

    With `normals`, the cross-section is a flat band: `radius` thick along the normal and
    `radius * flat` wide across it (collars, cuffs lying on a surface).
    """
    n = len(path)
    radius = np.broadcast_to(np.asarray(radius, float), (n,))
    flat = np.broadcast_to(np.asarray(flat, float), (n,))
    tang = np.gradient(path, axis=0)
    tang /= np.linalg.norm(tang, axis=1)[:, None]
    verts, faces = [], []
    up = np.array([0, 0, 1.0])
    for i in range(n):
        if normals is not None:
            b2 = normals[i] - tang[i] * normals[i].dot(tang[i])
            b2 /= np.linalg.norm(b2)
            b1 = np.cross(tang[i], b2)
        else:
            b1 = np.cross(tang[i], up)
            if np.linalg.norm(b1) < 1e-3:
                b1 = np.cross(tang[i], np.array([0, 1.0, 0]))
            b1 /= np.linalg.norm(b1)
            b2 = np.cross(tang[i], b1)
        for k in range(segs):
            a = 2 * math.pi * k / segs
            ca, sa = math.cos(a), math.sin(a)
            verts.append(path[i] + radius[i] * (b1 * np.sign(ca) * abs(ca) ** 0.6 * flat[i] + b2 * np.sign(sa) * abs(sa) ** 0.8))
    closed = np.linalg.norm(path[0] - path[-1]) < 1e-5
    rows = n - 1 if not closed else n - 1
    for i in range(rows):
        for k in range(segs):
            faces.append((i * segs + k, i * segs + (k + 1) % segs, (i + 1) * segs + (k + 1) % segs, (i + 1) * segs + k))
    me = bpy.data.meshes.new(name)
    me.from_pydata([tuple(v) for v in verts], [], faces)
    for pl in me.polygons:
        pl.use_smooth = True
    me.materials.append(mat)
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    src = np.array([S.kd.find(v)[1] for v in verts])
    copy_weights(ob, h, src)
    ob.parent = arm
    am = ob.modifiers.new("Armature", "ARMATURE")
    am.object = arm
    ss = ob.modifiers.new("Subsurf", "SUBSURF")
    ss.levels, ss.render_levels = 1, 2
    return ob


def dress(S: Surface, h, arm, bones: dict, p: dict, helper_skirt: np.ndarray):
    co, n = S.co, S.n
    x, y, z = co[:, 0], co[:, 1], co[:, 2]
    head_z, neck_z = bones["head"][2], bones["neck_01"][2]
    hip_z = bones["pelvis"][2]
    knee_z = bones["calf_l"][2]
    ankle_z = bones["foot_l"][2]
    mats = {
        "sweater": cloth_material("dma_sweater", p["sweater"], 0.85, 0.6, 180.0, 0.25, "rib"),
        "coat": cloth_material("dma_coat", p["coat"], 0.8, 0.25, 140.0, 0.18, sheen_tint="#fff0c8"),
        "fleece": cloth_material("dma_fleece", p["fleece"], 0.95, 1.0, 260.0, 0.6, "fleece"),
        "scarf": cloth_material("dma_scarf", p["scarf"], 0.9, 0.8, 55.0, 0.9, "rib"),
        "skirt": cloth_material("dma_skirt", p["skirt"], 0.85, 0.4, 120.0, 0.1),
        "boots": cloth_material("dma_boots", p["boots"], 0.45, 0.0, 30.0, 0.05),
    }
    out = []

    def beyond(joint_a, joint_b, margin):
        """True for vertices past joint_b along the limb a->b (e.g. hands past the wrist)."""
        a, b = bones[joint_a], bones[joint_b]
        ax = (b - a) / np.linalg.norm(b - a)
        return (((co - b) @ ax) > margin) & (np.linalg.norm(co - b, axis=1) < 0.3)

    hands = beyond("lowerarm_l", "hand_l", -0.005) | beyond("lowerarm_r", "hand_r", -0.005)
    in_head = z > neck_z + 0.015
    torso_arms = (z > hip_z - 0.08) & ~hands & ~in_head
    # sweater (turtleneck): torso, arms, neck up under the jaw
    turtle = torso_arms | ((z > neck_z - 0.02) & (z < neck_z + 0.045) & (np.abs(x) < 0.07) & ~in_head)
    turtle &= ~(((z > neck_z + 0.015)) & (y < bones["head"][1] - 0.02))
    sw = shell("ada_sweater", S, h, arm, turtle & ~hands, 0.006, mats["sweater"], 0.003)
    out.append(sw)
    # coat: V opening at the front over the chest
    chest_y = bones["spine_03"][1]
    open_top, open_bot = neck_z - 0.03, bones["spine_02"][2] - 0.04
    open_w = 0.075 * smoothstep(open_bot, open_top, z)
    front = y < chest_y - 0.02
    opening = front & (np.abs(x) < open_w) & (z > open_bot)
    coat_sel = (z > hip_z - 0.12) & (z < neck_z - 0.025) & ~hands & ~opening
    coat_off = lambda idx: 0.017 + 0.004 * (np.abs(x[idx]) > 0.15)
    out.append(shell("ada_coat", S, h, arm, coat_sel, coat_off, mats["coat"], 0.006))
    # collar: a soft fleece band from the chest, over the shoulders and round the back of the neck
    def hit(origin, direction):
        loc, nrm, _, _ = S.bvh.ray_cast(Vector(origin), Vector(direction))
        return (np.array(loc), np.array(nrm)) if loc is not None else (None, None)

    def collar_side(sx):
        pts = []
        for zz in np.linspace(open_bot + 0.01, open_top - 0.01, 9):  # up the lapel
            ow = 0.075 * smoothstep(open_bot, open_top, zz)
            pts.append(hit((sx * (ow + 0.028), -0.6, zz), (0, 1, 0)))
        cz = neck_z - 0.045
        for th in np.linspace(0.15, 1.0, 8) * math.pi / 2:  # round the side of the neck to the back
            o = np.array([sx * 0.6 * math.cos(th), bones["neck_01"][1] - 0.6 * math.sin(-th) * 0 + 0.6 * math.sin(th), cz + 0.012 * math.sin(th)])
            pts.append(hit(o, (np.array([0, bones["neck_01"][1], cz]) - o)))
        return [(q, n_) for q, n_ in pts if q is not None]

    left, right = collar_side(1.0), collar_side(-1.0)
    seq = left + right[::-1]
    P = np.array([q for q, _ in seq])
    Nn = np.array([n_ for _, n_ in seq])
    for _ in range(3):
        P[1:-1] = (P[:-2] + 2 * P[1:-1] + P[2:]) / 4
        Nn[1:-1] = (Nn[:-2] + 2 * Nn[1:-1] + Nn[2:]) / 4
    Nn /= np.linalg.norm(Nn, axis=1)[:, None]
    seg = np.linalg.norm(np.diff(P, axis=0), axis=1)
    sl = np.concatenate([[0], np.cumsum(seg)])
    ts = np.linspace(0, sl[-1], 60)
    P = np.stack([np.interp(ts, sl, P[:, i]) for i in range(3)], 1)
    Nn = np.stack([np.interp(ts, sl, Nn[:, i]) for i in range(3)], 1)
    Nn /= np.linalg.norm(Nn, axis=1)[:, None]
    u = ts / sl[-1]
    edge = np.minimum(u, 1 - u)  # 0 at the lapel tips, 0.5 at the back of the neck
    thick = 0.014 + 0.004 * smoothstep(0.0, 0.2, edge)
    width = (0.6 + 1.9 * smoothstep(0.0, 0.18, edge)) * (1.0 - 0.25 * smoothstep(0.3, 0.5, edge))
    out.append(tube("ada_collar", P + Nn * (0.03 + thick)[:, None], thick, mats["fleece"], arm, h, S, flat=width * 1.0, segs=24, normals=Nn))
    # cuffs: fleece rings round the sleeve ends
    for s_ in ("l", "r"):
        a_, b_ = bones[f"lowerarm_{s_}"], bones[f"hand_{s_}"]
        ax = (b_ - a_) / np.linalg.norm(b_ - a_)
        c = b_ - ax * 0.045
        near = np.linalg.norm(co - c, axis=1) < 0.06
        rel = co[near] - c
        rad = np.linalg.norm(rel - np.outer(rel @ ax, ax), axis=1).mean() if near.any() else 0.03
        e1 = np.cross(ax, [0, 0, 1.0])
        e1 /= np.linalg.norm(e1)
        e2 = np.cross(ax, e1)
        ang = np.linspace(0, 2 * math.pi, 33)
        nr = np.outer(np.cos(ang), e1) + np.outer(np.sin(ang), e2)
        ring = c + nr * (rad + 0.03)
        out.append(tube(f"ada_cuff_{s_}", ring, 0.014, mats["fleece"], arm, h, S, flat=2.6, segs=20, normals=nr))
    # lower coat and skirt from the MPFB skirt helper (a tube bridging the legs)
    hs = helper_skirt
    if len(hs):
        for name, zcut, off, mat, th in (("ada_coat_skirt", knee_z + 0.02, 0.026, mats["coat"], 0.006), ("ada_skirt", knee_z - 0.0, 0.014, mats["skirt"], 0.004)):
            P, F = hs
            keep = P[:, 2] > zcut
            idx = {i: k for k, i in enumerate(np.flatnonzero(keep))}
            faces = [tuple(idx[v] for v in f) for f in F if all(keep[v] for v in f)]
            c2 = P[keep]
            ctr = np.array([0, c2[:, 1].mean(), 0])
            radial = c2 - ctr
            radial[:, 2] = 0
            radial /= np.linalg.norm(radial, axis=1)[:, None]
            flare = off + 0.035 * smoothstep(hip_z, zcut, c2[:, 2]) * (name == "ada_coat_skirt")
            verts = c2 + radial * flare[:, None]
            me = bpy.data.meshes.new(name)
            me.from_pydata([tuple(v) for v in verts], [], faces)
            for pl in me.polygons:
                pl.use_smooth = True
            me.materials.append(mat)
            ob = bpy.data.objects.new(name, me)
            bpy.context.scene.collection.objects.link(ob)
            copy_weights(ob, h, np.array([S.kd.find(v)[1] for v in c2]))
            ob.parent = arm
            ob.modifiers.new("Armature", "ARMATURE").object = arm
            so = ob.modifiers.new("Solidify", "SOLIDIFY")
            so.thickness, so.offset = th, 1.0
            ss = ob.modifiers.new("Subsurf", "SUBSURF")
            ss.levels, ss.render_levels = 1, 2
            out.append(ob)
    # boots
    # boots: the convex hull of each foot (no toes), rounded by subdivision
    for sx, nm in ((1, "l"), (-1, "r")):
        sel = (z < ankle_z + 0.1) & (x * sx > 0.02)
        idx = np.flatnonzero(sel)
        pts = co[idx] + n[idx] * 0.007
        bm = bmesh.new()
        for q in pts:
            bm.verts.new(q)
        bmesh.ops.convex_hull(bm, input=bm.verts[:])
        bm.verts.ensure_lookup_table()
        for v in [v for v in bm.verts if not v.link_faces]:
            bm.verts.remove(v)
        me = bpy.data.meshes.new(f"ada_boot_{nm}")
        bm.to_mesh(me)
        bm.free()
        for pl in me.polygons:
            pl.use_smooth = True
        me.materials.append(mats["boots"])
        ob = bpy.data.objects.new(f"ada_boot_{nm}", me)
        bpy.context.scene.collection.objects.link(ob)
        copy_weights(ob, h, np.array([S.kd.find(v.co)[1] for v in me.vertices]))
        ob.parent = arm
        ob.modifiers.new("Armature", "ARMATURE").object = arm
        ss = ob.modifiers.new("Subsurf", "SUBSURF")
        ss.levels, ss.render_levels = 2, 2
        out.append(ob)
    # scarf: a chunky cowl of a few loops round the neck plus two hanging ends
    nb = bones["neck_01"]
    ring_r = np.array([0.075, 0.07])
    cz = neck_z - 0.005
    loops = []
    for k, (dz, rr, tilt) in enumerate(((0.0, 1.0, 0.0), (0.035, 0.93, 0.25), (-0.03, 1.06, -0.2))):
        a = np.linspace(0, 2 * math.pi, 49)
        ring = np.stack([nb[0] + ring_r[0] * rr * np.cos(a), nb[1] - 0.005 + ring_r[1] * rr * np.sin(a), cz + dz + 0.02 * np.sin(a + tilt) * (1 if k else 0) - 0.015 * (np.sin(a) < 0) * np.abs(np.sin(a))], 1)
        ring[-1] = ring[0]
        loops.append(tube(f"ada_scarf_loop{k}", ring, 0.027, mats["scarf"], arm, h, S, flat=1.1))
    out += loops
    for s, dx, z1 in (("l", 0.016, bones["spine_01"][2] + 0.03), ("r", -0.02, bones["spine_01"][2] - 0.01)):
        zs = np.linspace(cz - 0.02, z1, 14)
        ys = []
        for zz in zs:
            hit_ = S.bvh.ray_cast(Vector((dx, -0.5, zz)), Vector((0, 1, 0)))[0]
            ys.append(hit_[1] if hit_ is not None else -0.12)
        ys = np.array(ys)
        fit = np.polyval(np.polyfit(zs, ys, 1), zs)  # hang straight, clear of the chest
        front = np.minimum(fit, ys) - 0.032
        path = np.stack([np.full_like(zs, dx), front, zs], 1)
        nrm = np.tile([0, -1.0, 0], (len(zs), 1))
        out.append(tube(f"ada_scarf_end_{s}", path, np.full(len(zs), 0.011), mats["scarf"], arm, h, S, flat=2.0, normals=nrm))
    # tights: legs on the body get their own material slot
    tights = cloth_material("dma_tights", p["tights"], 0.55, 0.5, 400.0, 0.02)
    h.data.materials.append(tights)
    leg_v = (z < hip_z - 0.05) & (np.abs(x) < 0.3) & ~hands
    h.data.materials.append(mats["boots"])  # feet inside the boots, in case toes poke through
    foot_v = z < ankle_z + 0.09
    mi = np.array([2 if all(foot_v[v] for v in pl) else 1 if all(leg_v[v] for v in pl) else 0 for pl in S.polys])
    h.data.polygons.foreach_set("material_index", mi)
    return [o for o in out if o is not None]


# --------------------------------------------------------------------------- main


DEFAULTS = {
    "macros": {"gender": 1.0, "age": 0.5, "muscle": 0.35, "weight": 0.3, "proportions": 0.8, "height": 0.35,
               "cupsize": 0.45, "firmness": 0.6, "race": {"asian": 0.15, "caucasian": 0.7, "african": 0.15}},
    "target_strength": 1.0,
    "eye_socket_scale": 1.45,
    "head_scale": 1.11,
    "face_soften": 0.6,
    "cheek_push": 0.005,
    "rig": "game_engine",
    "eyeball_fit": 1.0,
    "eye_turn_deg": 3.0,
    "iris_angle": 0.72,
    "pupil_angle": 0.28,
    "iris_color": "#7a4a26",
    "lash_len": 0.0085,
    "lash_radius": 0.00045,
    "brow_hairs": 420,
    "brow_lift": 0.021,
    "brow_radius": 0.00022,
    "brow_color": "#4a2c1c",
    "skin": "#eaae8a",
    "lip": "#c84a48",
    "blush": "#e8806e",
    "hair_color": "#6b4630",
    "part_x": -0.026,
    "bob_end": 0.0,
    "hair_volume": 0.032,
    "wave_amp": 0.013,
    "wave_len": 0.12,
    "end_curl": 0.012,
    "bob_width": 1.0,
    "hair_strands": 40000,
    "clump": 0.85,
    "clump_radius": 0.013,
    "frizz": 0.00012,
    "hair_radius": 0.00028,
    "seed": 71,
    "sweater": "#8d8a86",
    "coat": "#d49a3a",
    "fleece": "#eadcc0",
    "scarf": "#e2685c",
    "skirt": "#3a3a3e",
    "tights": "#2e2e33",
    "boots": "#9a6236",
}


def build(params: dict) -> dict:
    p = {**DEFAULTS, **params}
    p["eye_socket_scale"] = p["eye_socket_scale"] * p.get("eye_scale", 1.0)
    # palette colours from the recipe are 2D-painted values; lit 3D materials need them richer
    for k, (sat, val) in {"skin": (1.6, 0.95), "hair_color": (1.35, 0.72), "coat": (1.25, 0.88)}.items():
        if f"palette_{k}" in p:
            p[k] = tone(p[f"palette_{k}"], sat, val)
    HumanService, TargetService, LocationService = load_mpfb()
    h, arm, g0, co_sty0 = build_body(HumanService, TargetService, LocationService, p)
    eye_centres = {}
    for side in ("l", "r"):
        e = co_sty0[g0[f"helper-{side}-eye"]]
        c = e.mean(0)
        eye_centres[side] = (c, float(np.linalg.norm(e - c, axis=1).mean()))
    # helper skirt geometry (stylised rest coords) before helpers go away
    skirt_idx = g0.get("helper-skirt", np.array([], int))
    sk_set = {int(i): k for k, i in enumerate(skirt_idx)}
    sk_faces = [tuple(sk_set[v] for v in pl.vertices) for pl in h.data.polygons if all(v in sk_set for v in pl.vertices)]
    helper_skirt = (co_sty0[skirt_idx], sk_faces)
    lash_helpers = {s: [co_sty0[g0[f"helper-{s}-eyelashes-{k}"]] for k in (1, 2)] for s in ("l", "r")}
    strip_helpers(h, g0)
    h.name = "ada_body"
    arm.name = "ada_rig"
    S = Surface(h)
    p["_eye_z"] = float(eye_centres["l"][0][2])
    p["_chin_z"] = float(S.co[S.g["lips"]][:, 2].min() - 0.035)
    bones = {b.name: np.array(arm.matrix_world @ b.head_local) for b in arm.data.bones}
    for o in bpy.data.objects:
        o.select_set(False)
    add_eyes(S, eye_centres, arm, p)
    lids = lid_edges(S, eye_centres, lash_helpers)
    add_lashes(S, eye_centres, lids, arm, p)
    _, brow_pts = add_brows(S, eye_centres, arm, p)
    paint_skin(h, S, eye_centres, lids, brow_pts, p)
    h.data.materials.clear()
    h.data.materials.append(skin_material(p))
    groom_hair(S, arm, p)
    garments = dress(S, h, arm, bones, p, helper_skirt)
    ss = h.modifiers.new("Subsurf", "SUBSURF")
    ss.levels, ss.render_levels = 1, 2
    for pl in h.data.polygons:
        pl.use_smooth = True
    # No MPFB leftovers in the saved file: drop its custom properties.
    for idb in list(bpy.data.objects) + list(bpy.data.meshes) + list(bpy.data.armatures):
        for k in [k for k in idb.keys() if k.lower().startswith("mpfb")]:
            del idb[k]
    S.me and bpy.data.meshes.remove(S.me)
    out = Path(p["out"])
    out.parent.mkdir(parents=True, exist_ok=True)
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(out), compress=True)
    key_names = [k.name for k in h.data.shape_keys.key_blocks]
    info = {
        "blend": str(out),
        "body_verts": len(h.data.vertices),
        "bones": len(arm.data.bones),
        "bone_names": [b.name for b in arm.data.bones],
        "shape_keys": key_names,
        "garments": [o.name for o in garments],
        "objects": sorted(o.name for o in bpy.data.objects),
    }
    (out.parent / "build.json").write_text(json.dumps(info, indent=2))
    return info


if __name__ == "__main__":
    params = json.loads(Path(sys.argv[-1]).read_text())
    info = build(params)
    print("BUILT", json.dumps({k: v for k, v in info.items() if k != "bone_names"}))
