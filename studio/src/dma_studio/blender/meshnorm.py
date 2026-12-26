"""Normalise a generated prop mesh (5:4:5a).

Implements 5:4:5a, 5:1:1c. One mesh object, front facing the kit's +y, origin at
the centre of its base, decimated to a triangle budget, textures capped at 2048
px. Size stays as generated; the assembly scales each placement from the recipe.
"""

from __future__ import annotations

import math
from pathlib import Path

import bpy
import bmesh  # noqa: I001 (bmesh needs bpy imported first)
from mathutils import Vector

from ..props import NORM_VERSION
MAX_TEXTURE = 2048
MATTE_ROUGHNESS = 0.7


def normalize(src: Path, dst: Path, tri_budget: int, face_turn_deg: float = 180.0) -> dict:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    if src.suffix.lower() == ".obj":
        # OBJ from the generator is y-up with its front toward +z, like glTF content.
        bpy.ops.wm.obj_import(filepath=str(src), forward_axis="NEGATIVE_Z", up_axis="Y")
    else:
        bpy.ops.import_scene.gltf(filepath=str(src))
    meshes = [o for o in bpy.data.objects if o.type == "MESH"]
    if not meshes:
        raise RuntimeError(f"{src.name}: no mesh in the generated file")
    for o in list(bpy.data.objects):
        if o.type != "MESH":
            bpy.data.objects.remove(o, do_unlink=True)
    bpy.ops.object.select_all(action="DESELECT")
    for o in meshes:
        o.select_set(True)
    bpy.context.view_layer.objects.active = meshes[0]
    if len(meshes) > 1:
        bpy.ops.object.join()
    ob = bpy.context.view_layer.objects.active
    ob.parent = None
    # Generated content faces +z (glTF) or is imported facing -y; the kit's props face +y.
    # The glTF importer leaves objects in quaternion mode, where an Euler turn would be ignored.
    ob.rotation_mode = "XYZ"
    ob.rotation_euler.z += math.radians(face_turn_deg)
    bpy.ops.object.transform_apply(location=True, rotation=True, scale=True)

    # glTF splits vertices along UV seams; weld them so decimation keeps the surface closed.
    bm = bmesh.new()
    bm.from_mesh(ob.data)
    bmesh.ops.remove_doubles(bm, verts=bm.verts, dist=1e-5)
    bm.to_mesh(ob.data)
    bm.free()
    tris_before = sum(len(p.vertices) - 2 for p in ob.data.polygons)
    if tris_before > tri_budget:
        mod = ob.modifiers.new("decimate", "DECIMATE")
        mod.ratio = tri_budget / tris_before
        bpy.ops.object.modifier_apply(modifier=mod.name)
    tris = sum(len(p.vertices) - 2 for p in ob.data.polygons)
    bm = bmesh.new()
    bm.from_mesh(ob.data)
    bmesh.ops.delete(bm, geom=[v for v in bm.verts if not v.link_faces], context="VERTS")
    bm.to_mesh(ob.data)
    bm.free()

    pts = [Vector(v.co) for v in ob.data.vertices]
    lo = Vector((min(p.x for p in pts), min(p.y for p in pts), min(p.z for p in pts)))
    hi = Vector((max(p.x for p in pts), max(p.y for p in pts), max(p.z for p in pts)))
    shift = Vector(((lo.x + hi.x) / 2, (lo.y + hi.y) / 2, lo.z))
    for v in ob.data.vertices:
        v.co -= shift
    ob.location = (0, 0, 0)
    ob.name = "prop"

    # The generator's MTL also names PBR maps it does not deliver; drop those empty images.
    for mat in bpy.data.materials:
        if mat.use_nodes:
            for n in list(mat.node_tree.nodes):
                if n.type == "TEX_IMAGE" and (n.image is None or n.image.size[0] == 0):
                    mat.node_tree.nodes.remove(n)
    for im in list(bpy.data.images):
        if im.size[0] == 0:
            bpy.data.images.remove(im)
    # Without its roughness and metallic maps the surface would read as glossy plastic.
    for mat in bpy.data.materials:
        bsdf = mat.node_tree.nodes.get("Principled BSDF") if mat.use_nodes else None
        if bsdf:
            for name, val in (("Roughness", MATTE_ROUGHNESS), ("Metallic", 0.0)):
                sock = bsdf.inputs[name]
                if not sock.is_linked:
                    sock.default_value = val
    for im in bpy.data.images:
        w, h = im.size
        if max(w, h) > MAX_TEXTURE:
            f = MAX_TEXTURE / max(w, h)
            im.scale(max(1, int(w * f)), max(1, int(h * f)))

    dst.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.export_scene.gltf(filepath=str(dst), export_format="GLB", use_selection=False)
    dims = hi - lo
    return {"tris_in": tris_before, "tris": tris, "size": [round(dims.x, 4), round(dims.y, 4), round(dims.z, 4)], "version": NORM_VERSION}
