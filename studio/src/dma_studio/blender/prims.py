"""Small `bpy`/`bmesh` geometry and material helpers for grey-box kit pieces.

Implements 5:4:5a, 5:4:9a (every object carries a `dma_path` custom property).
"""

from __future__ import annotations

import math

import bmesh
import bpy
from mathutils import Matrix, Vector

_MATS: dict[str, bpy.types.Material] = {}


def reset() -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    _MATS.clear()


def srgb(c: str | tuple[float, float, float]) -> tuple[float, float, float, float]:
    """Hex or sRGB tuple to linear RGBA."""
    if isinstance(c, str):
        h = c.lstrip("#")
        c = tuple(int(h[i : i + 2], 16) / 255 for i in (0, 2, 4))  # type: ignore[assignment]
    lin = [x / 12.92 if x <= 0.04045 else ((x + 0.055) / 1.055) ** 2.4 for x in c]  # type: ignore[union-attr]
    return (lin[0], lin[1], lin[2], 1.0)


def material(
    name: str,
    color: str | tuple[float, float, float],
    roughness: float = 0.7,
    metallic: float = 0.0,
    emission: float = 0.0,
    pattern: str | None = None,
    pattern_scale: float = 1.0,
    pattern_color2: str | None = None,
    facing_x: bool = False,
    alpha: float = 1.0,
) -> bpy.types.Material:
    if name in _MATS:
        return _MATS[name]
    m = bpy.data.materials.new(name)
    nt = m.node_tree
    bsdf = nt.nodes.get("Principled BSDF")
    base = srgb(color)
    bsdf.inputs["Base Color"].default_value = base
    bsdf.inputs["Roughness"].default_value = roughness
    bsdf.inputs["Metallic"].default_value = metallic
    if alpha < 1.0:
        # Thin glass as a blended, see-through surface: reliable in EEVEE and Cycles.
        bsdf.inputs["Alpha"].default_value = alpha
        if hasattr(m, "surface_render_method"):
            m.surface_render_method = "BLENDED"
    if emission > 0:
        bsdf.inputs["Emission Color"].default_value = base
        bsdf.inputs["Emission Strength"].default_value = emission
    if pattern in ("stone", "flagstone", "planks"):
        coord = nt.nodes.new("ShaderNodeTexCoord")
        brick = nt.nodes.new("ShaderNodeTexBrick")
        sep = nt.nodes.new("ShaderNodeSeparateXYZ")
        comb = nt.nodes.new("ShaderNodeCombineXYZ")
        nt.links.new(coord.outputs["Object"], sep.inputs["Vector"])
        # brick u runs along the wall, v up it: (x, z) for walls facing y, (y, z) facing x, (x, y) for floors
        u, v = ("Y", "Z") if facing_x else (("X", "Z") if pattern == "stone" else ("X", "Y"))
        flag = pattern == "flagstone"  # large floor flags: stone, laid in the floor plane
        if flag:
            pattern = "stone"
        nt.links.new(sep.outputs[u], comb.inputs["X"])
        nt.links.new(sep.outputs[v], comb.inputs["Y"])
        nt.links.new(comb.outputs["Vector"], brick.inputs["Vector"])
        c2 = srgb(pattern_color2) if pattern_color2 else tuple(v * 0.8 for v in base[:3]) + (1.0,)
        brick.inputs["Color1"].default_value = base
        brick.inputs["Color2"].default_value = c2
        brick.inputs["Mortar"].default_value = tuple(v * 0.55 for v in base[:3]) + (1.0,)
        if pattern == "stone":
            brick.inputs["Scale"].default_value = 1.6 * pattern_scale
            brick.inputs["Mortar Size"].default_value = 0.018
            brick.inputs["Brick Width"].default_value = 0.9 if flag else 0.6
            brick.inputs["Row Height"].default_value = 0.6 if flag else 0.3
        else:
            brick.inputs["Scale"].default_value = 1.0 * pattern_scale
            brick.inputs["Mortar Size"].default_value = 0.006
            brick.inputs["Brick Width"].default_value = 2.4
            brick.inputs["Row Height"].default_value = 0.18
        if pattern == "stone":
            # Recessed mortar and bevel-like block edges, plus weathering in the block colour.
            bump = nt.nodes.new("ShaderNodeBump")
            bump.invert = True
            bump.inputs["Strength"].default_value = 0.6
            bump.inputs["Distance"].default_value = 0.03
            nt.links.new(brick.outputs["Fac"], bump.inputs["Height"])
            nt.links.new(bump.outputs["Normal"], bsdf.inputs["Normal"])
            noise = nt.nodes.new("ShaderNodeTexNoise")
            noise.inputs["Scale"].default_value = 9.0
            noise.inputs["Detail"].default_value = 6.0
            nt.links.new(comb.outputs["Vector"], noise.inputs["Vector"])
            mix = nt.nodes.new("ShaderNodeMix")
            mix.data_type = "RGBA"
            mix.blend_type = "MULTIPLY"
            mix.inputs["Factor"].default_value = 0.35
            nt.links.new(brick.outputs["Color"], mix.inputs["A"])
            nt.links.new(noise.outputs["Color"], mix.inputs["B"])
            nt.links.new(mix.outputs["Result"], bsdf.inputs["Base Color"])
        else:
            nt.links.new(brick.outputs["Color"], bsdf.inputs["Base Color"])
    _MATS[name] = m
    return m


def tag(obj: bpy.types.Object, path: str, **props: object) -> bpy.types.Object:
    obj["dma_path"] = path
    for k, v in props.items():
        obj[k] = v
    return obj


def root(path: str, position, rotation_deg: float = 0.0, scale: float = 1.0) -> bpy.types.Object:
    e = bpy.data.objects.new(path, None)
    bpy.context.scene.collection.objects.link(e)
    e.location = Vector(position)
    e.rotation_euler = (0, 0, math.radians(rotation_deg))
    e.scale = (scale, scale, scale)
    return tag(e, path)


def _link(name: str, bm: bmesh.types.BMesh, mats, parent, path: str) -> bpy.types.Object:
    me = bpy.data.meshes.new(name)
    bm.to_mesh(me)
    bm.free()
    for m in mats if isinstance(mats, (list, tuple)) else [mats]:
        me.materials.append(m)
    for p in me.polygons:
        p.use_smooth = False
    ob = bpy.data.objects.new(name, me)
    bpy.context.scene.collection.objects.link(ob)
    if parent is not None:
        ob.parent = parent
    return tag(ob, path)


def box(name, size, center, mat, parent=None, path="", bevel=0.0) -> bpy.types.Object:
    bm = bmesh.new()
    bmesh.ops.create_cube(bm, size=1.0)
    bmesh.ops.transform(bm, matrix=Matrix.Translation(center) @ Matrix.Diagonal((*size, 1)), verts=bm.verts)
    ob = _link(name, bm, mat, parent, path)
    if bevel > 0:
        mod = ob.modifiers.new("bevel", "BEVEL")
        mod.width = bevel
        mod.segments = 2
        mod.limit_method = "ANGLE"
    return ob


def add_boxes(bm: bmesh.types.BMesh, boxes, mat_index_layer=None) -> None:
    """Append many boxes (size, center, rot_z, mat_index) to one bmesh."""
    for size, center, rot, mi in boxes:
        ret = bmesh.ops.create_cube(bm, size=1.0)
        m = Matrix.Translation(center) @ Matrix.Rotation(rot, 4, "Z") @ Matrix.Diagonal((*size, 1))
        bmesh.ops.transform(bm, matrix=m, verts=ret["verts"])
        faces = {f for v in ret["verts"] for f in v.link_faces}
        for f in faces:
            f.material_index = mi


def cylinder(name, radius, depth, center, mat, parent=None, path="", segments=24, axis="Z", radius2=None) -> bpy.types.Object:
    bm = bmesh.new()
    bmesh.ops.create_cone(
        bm, cap_ends=True, segments=segments, radius1=radius, radius2=radius if radius2 is None else radius2, depth=depth
    )
    rot = {"Z": Matrix(), "X": Matrix.Rotation(math.pi / 2, 4, "Y"), "Y": Matrix.Rotation(math.pi / 2, 4, "X")}[axis]
    bmesh.ops.transform(bm, matrix=Matrix.Translation(center) @ rot, verts=bm.verts)
    ob = _link(name, bm, mat, parent, path)
    _smooth(ob)
    return ob


def sphere(name, radius, center, mat, parent=None, path="", scale=(1, 1, 1), segments=24) -> bpy.types.Object:
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=segments, v_segments=segments // 2, radius=radius)
    bmesh.ops.transform(bm, matrix=Matrix.Translation(center) @ Matrix.Diagonal((*scale, 1)), verts=bm.verts)
    ob = _link(name, bm, mat, parent, path)
    _smooth(ob)
    return ob


def capsule(name, radius, p0, p1, mat, parent=None, path="") -> bpy.types.Object:
    """Capsule between two local points."""
    a, b = Vector(p0), Vector(p1)
    length = (b - a).length
    bm = bmesh.new()
    bmesh.ops.create_uvsphere(bm, u_segments=20, v_segments=12, radius=radius)
    for v in bm.verts:
        v.co.z += length / 2 if v.co.z > 1e-6 else (-length / 2 if v.co.z < -1e-6 else 0)
    rot = (b - a).to_track_quat("Z", "Y").to_matrix().to_4x4() if length > 1e-6 else Matrix()
    bmesh.ops.transform(bm, matrix=Matrix.Translation((a + b) / 2) @ rot, verts=bm.verts)
    ob = _link(name, bm, mat, parent, path)
    _smooth(ob)
    return ob


def torus(name, major, minor, center, mat, parent=None, path="", axis="Y") -> bpy.types.Object:
    bm = bmesh.new()
    segs, ring = 24, 10
    verts = []
    for i in range(segs):
        u = 2 * math.pi * i / segs
        row = []
        for j in range(ring):
            w = 2 * math.pi * j / ring
            r = major + minor * math.cos(w)
            row.append(bm.verts.new((r * math.cos(u), r * math.sin(u), minor * math.sin(w))))
        verts.append(row)
    for i in range(segs):
        for j in range(ring):
            bm.faces.new((verts[i][j], verts[(i + 1) % segs][j], verts[(i + 1) % segs][(j + 1) % ring], verts[i][(j + 1) % ring]))
    rot = {"Z": Matrix(), "Y": Matrix.Rotation(math.pi / 2, 4, "X"), "X": Matrix.Rotation(math.pi / 2, 4, "Y")}[axis]
    bmesh.ops.transform(bm, matrix=Matrix.Translation(center) @ rot, verts=bm.verts)
    ob = _link(name, bm, mat, parent, path)
    _smooth(ob)
    return ob


def arch_ring(name, r_in, r_out, depth, center, mat, parent=None, path="", segments=24) -> bpy.types.Object:
    """Half annulus in the xz plane (an arch surround), centred at the springing line."""
    bm = bmesh.new()
    cx, cy, cz = center
    rings = []
    for k in range(segments + 1):
        a = math.pi * k / segments
        ca, sa = math.cos(a), math.sin(a)
        rings.append([bm.verts.new((cx + r * ca, cy + dy, cz + r * sa)) for r in (r_in, r_out) for dy in (-depth / 2, depth / 2)])
    for a, b in zip(rings, rings[1:]):
        # vertex order per ring: in-front, in-back, out-front, out-back
        for i, j in ((0, 2), (2, 3), (3, 1), (1, 0)):
            bm.faces.new((a[i], a[j], b[j], b[i]))
    for ring in (rings[0], rings[-1]):
        bm.faces.new((ring[0], ring[2], ring[3], ring[1]))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return _link(name, bm, mat, parent, path)


def arc_solid(name, r_in, r_out, x0, x1, z0, mat, parent=None, path="", segments=32) -> bpy.types.Object:
    """Half-annulus swept along x: barrel vault (or rib) springing at height z0."""
    bm = bmesh.new()
    rings = []
    for x in (x0, x1):
        inner = [bm.verts.new((x, r_in * math.cos(math.pi * i / segments), z0 + r_in * math.sin(math.pi * i / segments))) for i in range(segments + 1)]
        outer = [bm.verts.new((x, r_out * math.cos(math.pi * i / segments), z0 + r_out * math.sin(math.pi * i / segments))) for i in range(segments + 1)]
        rings.append((inner, outer))
    (i0, o0), (i1, o1) = rings
    for k in range(segments):
        bm.faces.new((i0[k], i0[k + 1], i1[k + 1], i1[k]))  # inner surface
        bm.faces.new((o0[k], o1[k], o1[k + 1], o0[k + 1]))  # outer surface
        bm.faces.new((i0[k], o0[k], o0[k + 1], i0[k + 1]))  # end cap x0
        bm.faces.new((i1[k], i1[k + 1], o1[k + 1], o1[k]))  # end cap x1
    for a, b in ((0, 0), (segments, segments)):
        bm.faces.new((i0[a], i1[a], o1[a], o0[a]))
    bmesh.ops.recalc_face_normals(bm, faces=bm.faces)
    return _link(name, bm, mat, parent, path)


def boolean_cut(target: bpy.types.Object, cutters: list[bpy.types.Object]) -> None:
    for c in cutters:
        mod = target.modifiers.new("cut", "BOOLEAN")
        mod.operation = "DIFFERENCE"
        mod.solver = "EXACT"
        mod.object = c
        with bpy.context.temp_override(object=target, active_object=target, selected_objects=[target]):
            bpy.ops.object.modifier_apply(modifier=mod.name)
        bpy.data.objects.remove(c, do_unlink=True)


def emitter(parent, path: str, kind: str, local) -> bpy.types.Object:
    """Marker where the lighting stage puts a practical light (5:4:6a)."""
    e = bpy.data.objects.new(f"{path}.emitter", None)
    bpy.context.scene.collection.objects.link(e)
    e.parent = parent
    e.location = Vector(local)
    return tag(e, path, dma_emits=kind)


def _smooth(ob: bpy.types.Object) -> None:
    for p in ob.data.polygons:
        p.use_smooth = True
