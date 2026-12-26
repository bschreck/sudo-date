"""Character look-dev stage: one neutral portrait set for judging character candidates.

Implements 5:4:7d. Every candidate (a GLB, or a .blend holding the assembled character)
is rendered on the same stage: a warm-grey cyclorama, a soft key, fill, rim and a small
eye light, Cycles, an 85 mm head-and-shoulders portrait and a 50 mm three-quarter full
body. Only the character differs between candidates.
"""

from __future__ import annotations

import math
from pathlib import Path

import bpy
from mathutils import Vector

from ..cache import gpu_lock
from . import prims as P

PORTRAIT = (1024, 1280)
FULL = (1024, 1280)


def _load(src: Path) -> list[bpy.types.Object]:
    before = set(bpy.data.objects)
    if src.suffix.lower() in (".glb", ".gltf"):
        bpy.ops.import_scene.gltf(filepath=str(src))
    else:
        with bpy.data.libraries.load(str(src), link=False) as (data_from, data_to):
            data_to.objects = list(data_from.objects)
        for o in data_to.objects:
            if o is not None and o.type not in ("CAMERA", "LIGHT"):
                bpy.context.scene.collection.objects.link(o)
    new = [o for o in bpy.data.objects if o not in before]
    # Meshy GLBs carry an unskinned helper sphere next to the skinned body.
    if any(o.type == "ARMATURE" for o in new):
        for o in [o for o in new if o.type == "MESH" and not o.modifiers and o.parent is None and len(o.data.vertices) < 600]:
            new.remove(o)
            bpy.data.objects.remove(o, do_unlink=True)
    return new


def _bounds(objs) -> tuple[Vector, Vector]:
    bpy.context.view_layer.update()
    dg = bpy.context.evaluated_depsgraph_get()
    pts = []
    for o in objs:
        if o.type != "MESH" or o.hide_render:
            continue
        ev = o.evaluated_get(dg)
        me = ev.to_mesh()
        pts += [ev.matrix_world @ v.co for v in me.vertices]
        ev.to_mesh_clear()
    lo = Vector((min(p.x for p in pts), min(p.y for p in pts), min(p.z for p in pts)))
    hi = Vector((max(p.x for p in pts), max(p.y for p in pts), max(p.z for p in pts)))
    return lo, hi


def _normalise(objs, height: float, face_turn_deg: float) -> tuple[Vector, Vector]:
    """Feet on the floor at the origin, scaled to the recipe height, facing -y (toward the camera)."""
    holder = bpy.data.objects.new("candidate", None)
    bpy.context.scene.collection.objects.link(holder)
    for o in objs:
        if o.parent is None:
            o.parent = holder
    holder.rotation_euler = (0, 0, math.radians(face_turn_deg))
    lo, hi = _bounds(objs)
    s = height / max(hi.z - lo.z, 1e-6)
    holder.scale = (s, s, s)
    lo, hi = _bounds(objs)
    holder.location -= Vector(((lo.x + hi.x) / 2, (lo.y + hi.y) / 2, lo.z))
    return _bounds(objs)


def _stage(height: float) -> None:
    sc = bpy.context.scene
    world = bpy.data.worlds.new("lookdev")
    sc.world = world
    world.node_tree.nodes["Background"].inputs["Color"].default_value = (0.42, 0.40, 0.38, 1.0)
    world.node_tree.nodes["Background"].inputs["Strength"].default_value = 0.08
    # Cyclorama: floor sweeping up into a back wall behind the character.
    cyc = P.material("lookdev_cyc", "#86868a", 0.9)
    bpy.ops.mesh.primitive_plane_add(size=1)
    fl = bpy.context.active_object
    fl.scale = (12, 12, 1)
    fl.data.materials.append(cyc)
    bpy.ops.mesh.primitive_cylinder_add(radius=3.0, depth=12, location=(0, 3.0, 3.0), rotation=(0, math.radians(90), 0), vertices=96)
    wall = bpy.context.active_object
    wall.data.materials.append(cyc)
    for o in (fl, wall):
        for p in o.data.polygons:
            p.use_smooth = True

    def area(name, loc, target, size, watts, kelvin, shape="DISK"):
        d = bpy.data.lights.new(name, "AREA")
        d.shape, d.size, d.energy = shape, size, watts
        d.use_temperature, d.temperature = True, kelvin
        ob = bpy.data.objects.new(name, d)
        sc.collection.objects.link(ob)
        ob.location = Vector(loc)
        ob.rotation_euler = (Vector(target) - Vector(loc)).to_track_quat("-Z", "Y").to_euler()
        return ob

    head = Vector((0, 0, height * 0.93))
    area("key", (-1.6, -2.0, height + 0.9), head, 1.6, 260, 6500)
    area("fill", (2.0, -2.2, height * 0.6), head, 2.4, 70, 6500)
    area("rim", (1.2, 1.8, height + 1.0), head, 1.0, 220, 6000)
    area("rim_l", (-1.4, 1.6, height + 0.6), head, 0.8, 120, 6000)
    # A small light beside the portrait lens puts a catchlight in real eyes.
    area("eye", (0.25, -1.6, height * 0.95), head, 0.15, 3.0, 6000)


def _camera(name: str, loc: Vector, target: Vector, lens: float):
    d = bpy.data.cameras.new(name)
    d.lens = lens
    d.dof.use_dof = True
    d.dof.aperture_fstop = 2.8 if lens > 70 else 5.6
    d.dof.focus_distance = (target - loc).length
    ob = bpy.data.objects.new(name, d)
    bpy.context.scene.collection.objects.link(ob)
    ob.location = loc
    ob.rotation_euler = (target - loc).to_track_quat("-Z", "Y").to_euler()
    return ob


def _handoff(objs, out_dir: Path) -> None:
    """Save the prepared character alone, textures packed, as `candidates/<char>_<line>/<name>.blend`
    in the cache, so another machine renders exactly this candidate from git plus the mirror (5:4:3a)."""
    from ..cache import CACHE_DIR

    name, cid = out_dir.name, out_dir.parent.name
    dst = CACHE_DIR / "candidates" / f"{cid}_{name.split('_')[0]}" / f"{name}.blend"
    dst.parent.mkdir(parents=True, exist_ok=True)
    try:
        bpy.ops.file.pack_all()
    except RuntimeError:
        pass
    keep = set()
    for o in objs:
        keep.add(o)
        keep.update(o.children_recursive)
    bpy.data.libraries.write(str(dst), keep, fake_user=True, compress=True)


def render(src: Path, out_dir: Path, height: float = 1.68, face_turn_deg: float = 0.0, samples: int = 96, prepare=None) -> dict[str, Path]:
    """Render `portrait.png` and `full.png` of one candidate into out_dir."""
    P.reset()  # factory settings, and forget materials cached by an earlier candidate in this process
    objs = _load(src)
    if prepare is not None:
        objs = prepare(objs) or objs
        _handoff(objs, out_dir)
    lo, hi = _normalise(objs, height, face_turn_deg)
    _stage(height)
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
    sc.cycles.samples = samples
    sc.cycles.use_denoising = True
    # Look-dev judges colour, so textures must render true: Khronos PBR Neutral keeps saturated
    # albedo (AgX would desaturate the mustard coat toward peach) under neutral-white lights.
    sc.view_settings.view_transform = "Khronos PBR Neutral"
    sc.view_settings.look = "None"
    rs.film_transparent = False
    rs.image_settings.file_format = "PNG"

    top = hi.z
    head_h = height / 7.5
    out_dir.mkdir(parents=True, exist_ok=True)
    out = {}
    # Portrait: 85 mm, head and shoulders, eye-level, a few degrees off axis.
    tgt = Vector((0, (lo.y + hi.y) / 2 - 0.02, top - head_h * 1.25))
    yaw = math.radians(12)
    dist = 1.75
    cam = _camera("portrait", tgt + Vector((math.sin(yaw) * dist, -math.cos(yaw) * dist, 0.02)), tgt, 85)
    cam.data.dof.focus_distance = dist - 0.08
    sc.camera = cam
    rs.resolution_x, rs.resolution_y = PORTRAIT
    rs.filepath = str(out_dir / "portrait.png")
    with gpu_lock():
        bpy.ops.render.render(write_still=True)
    out["portrait"] = out_dir / "portrait.png"
    # Full body: 50 mm, three-quarter, from chest height.
    tgt = Vector((0, 0, height * 0.5))
    yaw = math.radians(30)
    dist = height * 1.75
    cam = _camera("full", tgt + Vector((math.sin(yaw) * dist, -math.cos(yaw) * dist, height * 0.12)), tgt, 50)
    sc.camera = cam
    rs.resolution_x, rs.resolution_y = FULL
    rs.filepath = str(out_dir / "full.png")
    with gpu_lock():
        bpy.ops.render.render(write_still=True)
    out["full"] = out_dir / "full.png"
    bpy.context.preferences.filepaths.save_version = 0
    bpy.ops.wm.save_as_mainfile(filepath=str(out_dir / "lookdev.blend"))
    from PIL import Image

    for k in ("portrait", "full"):
        Image.open(out[k]).convert("RGB").save(out_dir / f"{k}.jpg", quality=88)
    return out
