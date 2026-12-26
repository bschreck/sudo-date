"""Neutral studio render of one normalised prop mesh, for tier comparisons (5:4:5c).

Implements 5:4:5c. Same light, camera angle, and grade for every version, so only
the mesh and its texture differ.
"""

from __future__ import annotations

import math
from pathlib import Path

import bpy
from mathutils import Vector


def render(glb: Path, out_png: Path, size: int = 768, yaw_deg: float = 25.0) -> None:
    bpy.ops.wm.read_factory_settings(use_empty=True)
    sc = bpy.context.scene
    bpy.ops.import_scene.gltf(filepath=str(glb))
    obs = [o for o in sc.objects if o.type == "MESH"]
    lo = Vector((min(v[i] for o in obs for v in (o.matrix_world @ Vector(c) for c in o.bound_box)) for i in range(3)))
    hi = Vector((max(v[i] for o in obs for v in (o.matrix_world @ Vector(c) for c in o.bound_box)) for i in range(3)))
    centre, extent = (lo + hi) / 2, max((hi - lo).length, 1e-3)

    world = bpy.data.worlds.new("studio")
    world.color = (0.5, 0.5, 0.5)
    sc.world = world
    nt = world.node_tree
    nt.nodes["Background"].inputs["Color"].default_value = (0.55, 0.55, 0.57, 1.0)
    nt.nodes["Background"].inputs["Strength"].default_value = 0.6
    for name, rot, energy in (("key", (50, 0, 35), 3.5), ("rim", (60, 0, 200), 2.0)):
        d = bpy.data.lights.new(name, "SUN")
        d.energy = energy
        d.angle = math.radians(10)
        ob = bpy.data.objects.new(name, d)
        ob.rotation_euler = tuple(math.radians(a) for a in rot)
        sc.collection.objects.link(ob)

    cam_d = bpy.data.cameras.new("cam")
    cam_d.lens = 50
    cam = bpy.data.objects.new("cam", cam_d)
    sc.collection.objects.link(cam)
    yaw = math.radians(yaw_deg)
    dist = extent * 1.9
    cam.location = centre + Vector((math.sin(yaw) * dist, dist * math.cos(yaw), extent * 0.45))
    direction = centre - cam.location
    cam.rotation_euler = direction.to_track_quat("-Z", "Y").to_euler()
    sc.camera = cam

    rs = sc.render
    rs.engine = "BLENDER_EEVEE"
    rs.resolution_x = rs.resolution_y = size
    sc.eevee.taa_render_samples = 32
    sc.view_settings.view_transform = "AgX"
    rs.image_settings.file_format = "PNG"
    rs.filepath = str(out_png)
    bpy.ops.render.render(write_still=True)
