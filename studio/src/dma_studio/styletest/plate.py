"""Café plate for the flat 2D test: the lit café without its characters or the table's two mugs, from `table_close`, plus a
table-only alpha so the cutout characters sit between the room and the table.

Run: python -m dma_studio.styletest.plate ROOM_LIT_BLEND OUT_DIR
"""

from __future__ import annotations

import sys
from pathlib import Path

import bpy
from mathutils import Vector

CAM = {"position": (0.0, -0.95, 1.24), "look_at": (0.0, 1.6, 1.08), "lens_mm": 38.0}  # scene.toml cameras.table_close
TABLE = ("props.cafe_table", "props.table_candle")


def _tree(o):
    yield o
    for c in o.children:
        yield from _tree(c)


def main(blend: Path, out: Path) -> None:
    out.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.open_mainfile(filepath=str(blend))
    sc = bpy.context.scene
    # the copy sits outside the stage cache, so its `//../../../` image paths are re-rooted at the stages directory
    stages = Path(__file__).resolve().parents[3] / ".cache" / "stages"
    if len(sys.argv) > 3:
        stages = Path(sys.argv[3])
    for im in bpy.data.images:
        if im.source == "FILE" and im.filepath.startswith("//../../../"):
            im.filepath = str(stages / im.filepath[len("//../../../"):])
    drop = set()
    for root in ("characters.ada", "characters.bram", "props.mug_a", "props.mug_b"):
        if root in bpy.data.objects:
            drop.update(_tree(bpy.data.objects[root]))
    for o in list(bpy.data.objects):
        if o.type == "ARMATURE" or any(m.type == "ARMATURE" for m in getattr(o, "modifiers", [])):
            drop.update(_tree(o))
    for name in ("mug", "mug.001"):
        if name in bpy.data.objects:
            drop.add(bpy.data.objects[name])
    for o in drop:
        bpy.data.objects.remove(o, do_unlink=True)
    cam_data = bpy.data.cameras.new("table_close")
    cam_data.lens = CAM["lens_mm"]
    cam = bpy.data.objects.new("table_close", cam_data)
    sc.collection.objects.link(cam)
    cam.location = CAM["position"]
    cam.rotation_euler = (Vector(CAM["look_at"]) - Vector(CAM["position"])).to_track_quat("-Z", "Y").to_euler()
    sc.camera = cam
    sc.render.resolution_x, sc.render.resolution_y, sc.render.resolution_percentage = 1280, 720, 100
    sc.render.image_settings.file_format = "PNG"
    sc.render.image_settings.color_mode = "RGBA"
    sc.render.filepath = str(out / "plate.png")
    bpy.ops.render.render(write_still=True)
    # table alpha: everything but the table and its candle hidden, transparent film
    keep = set()
    for n in TABLE:
        if n in bpy.data.objects:
            keep.update(_tree(bpy.data.objects[n]))
    for o in bpy.data.objects:
        if o.type in ("MESH", "CURVE", "FONT") and o not in keep:
            o.hide_render = True
    sc.render.film_transparent = True
    sc.render.filepath = str(out / "table_alpha.png")
    bpy.ops.render.render(write_still=True)
    for o in bpy.data.objects:
        o.hide_render = False
    for o in drop:
        pass
    id_pass(sc, out / "object_id.png")
    print("objects dropped", len(drop))


def id_pass(sc, path: Path) -> None:
    """Every mesh as one flat, unlit colour of its own (no antialiasing), so restyle.py can outline objects and shade
    each one in a few flat tones."""
    world = bpy.data.worlds.new("id_black")
    world.color = (0, 0, 0)
    sc.world = world
    sc.view_settings.view_transform = "Standard"
    sc.view_settings.look = "None"
    sc.render.film_transparent = False
    sc.render.filter_size = 0.0
    if hasattr(sc.eevee, "taa_render_samples"):
        sc.eevee.taa_render_samples = 1
    k = 0
    for o in bpy.data.objects:
        if o.type not in ("MESH", "CURVE", "FONT") or o.hide_render:
            continue
        k += 1
        col = ((k * 37) % 251 / 255, (k * 91) % 241 / 255, (k * 173) % 239 / 255, 1.0)
        m = bpy.data.materials.new(f"id_{k}")
        m.use_nodes = True
        nt = m.node_tree
        for n in list(nt.nodes):
            nt.nodes.remove(n)
        em = nt.nodes.new("ShaderNodeEmission")
        em.inputs["Color"].default_value = col
        outn = nt.nodes.new("ShaderNodeOutputMaterial")
        nt.links.new(em.outputs[0], outn.inputs["Surface"])
        if not o.material_slots:
            o.data.materials.append(m)
        for slot in o.material_slots:
            slot.link = "OBJECT"
            slot.material = m
    for o in bpy.data.objects:
        if o.type == "LIGHT":
            o.hide_render = True
    sc.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)


if __name__ == "__main__":
    main(Path(sys.argv[1]), Path(sys.argv[2]))
