"""Blender-side stages: assemble, light, and render.

Implements 5:4:3a (each stage reads only its inputs), 5:4:6, 5:4:6a, 5:4:7j (character light rig), 5:4:8a, 5:4:8b (EEVEE attribute packing, `eevee.py`).
"""

from __future__ import annotations

import contextlib
import math
import time
from pathlib import Path
from typing import Any

import bpy
from mathutils import Vector

from ..recipe import Camera, Recipe
from . import eevee, kit
from . import prims as P


def assemble(recipe: Recipe, out_blend: Path) -> None:
    kit.build(recipe)
    _save(out_blend)


def light(recipe: Recipe, lighting: dict[str, Any], in_blend: Path, out_blend: Path) -> None:
    bpy.ops.wm.open_mainfile(filepath=str(in_blend))
    scene = bpy.context.scene
    env = recipe.environment
    L, W, H, t = env.length, env.width, env.wall_height, env.wall_thickness

    # World
    world = bpy.data.worlds.new("world")
    scene.world = world
    bg = world.node_tree.nodes["Background"]
    bg.inputs["Color"].default_value = P.srgb(lighting["world_color"])
    bg.inputs["Strength"].default_value = lighting["world_strength"]
    sky = lighting.get("sky")
    if sky:
        # Horizon-to-zenith gradient (sunset glow low, blue above) seen through the windows.
        nt = world.node_tree
        coord = nt.nodes.new("ShaderNodeTexCoord")
        sep = nt.nodes.new("ShaderNodeSeparateXYZ")
        ramp = nt.nodes.new("ShaderNodeValToRGB")
        els = ramp.color_ramp.elements
        els[0].position, els[0].color = 0.0, P.srgb(sky["horizon"])
        els[1].position, els[1].color = sky.get("blend", 0.35), P.srgb(sky["zenith"])
        if "glow" in sky:
            g = els.new(sky.get("glow_height", 0.08))
            g.color = P.srgb(sky["glow"])
        nt.links.new(coord.outputs["Generated"], sep.inputs["Vector"])
        nt.links.new(sep.outputs["Z"], ramp.inputs["Fac"])
        nt.links.new(ramp.outputs["Color"], bg.inputs["Color"])

    # Sun or moon: azimuth measured from +x toward +y, light travels inward.
    sun_cfg = lighting["sun"]
    if sun_cfg.get("enabled", True) and sun_cfg["strength"] > 0:
        az, el = math.radians(sun_cfg["azimuth_deg"]), math.radians(sun_cfg["elevation_deg"])
        to_sun = Vector((math.cos(az) * math.cos(el), math.sin(az) * math.cos(el), math.sin(el)))
        sun = _light("sun", "SUN", sun_cfg["color"], sun_cfg["strength"])
        sun.rotation_euler = to_sun.to_track_quat("Z", "Y").to_euler()
        sun.data.angle = math.radians(sun_cfg.get("angle_deg", 1.0))

    # Sky glow in each window opening, facing into the room.
    win = lighting["window"]
    rect_h = env.window_height - env.window_width / 2
    for i, x in enumerate(env.windows):
        a = _light(f"window_{i}", "AREA", win["color"], win["strength"] * env.window_width * env.window_height)
        a.data.shape = "RECTANGLE"
        a.data.size, a.data.size_y = env.window_width, env.window_height
        a.location = (x, W / 2 + t + 0.05, env.window_sill + rect_h / 2 + env.window_width / 4)
        a.rotation_euler = Vector((0, -1, 0)).to_track_quat("-Z", "Y").to_euler()
        # Kept low so the sky light does not fog the windows over the backdrop.
        a.data.volume_factor = win.get("haze", 1.0)

    # Soft fill from the vault.
    fill = lighting["fill"]
    f = _light("fill", "AREA", fill["color"], fill["strength"] * L * W * 10)
    f.data.shape = "RECTANGLE"
    f.data.size, f.data.size_y = L * 0.8, W * 0.6
    f.location = (0, 0, H + W / 2 - 0.5)
    f.data.use_shadow = False

    # Practical lights on every prop tagged `emits` (5:4:6a).
    emits = {k for k, p in recipe.props.items() if "emits" in p.tags}
    pract = lighting.get("practicals", {})
    for ob in list(scene.objects):
        kind = ob.get("dma_emits")
        if not kind or ob["dma_path"].split(".", 1)[1] not in emits:
            continue
        cfg = pract.get(kind)
        if not cfg:
            continue
        lt = _light(f"{ob['dma_path']}.light", "POINT", cfg.get("color"), cfg["watts"], cfg.get("kelvin"))
        lt.data.shadow_soft_size = cfg.get("radius", 0.05)
        # How much a practical lights the haze: a little glow, but no fog veil in front of the fire.
        lt.data.volume_factor = cfg.get("haze", 0.3)
        lt.location = ob.matrix_world.translation
        lt["dma_path"] = ob["dma_path"]

    # The character light rig (5:4:7j): per character, small soft lights placed around the eyes in the
    # character's own frame and linked to that character only, so faces, hair and outfits read true
    # without lifting the room's low-key mood.
    _character_lights(recipe, scene, lighting.get("character_lights", {}))

    # Volumetric haze filling the hall.
    haze = lighting["haze"]
    if haze["density"] > 0:
        vol = P.box("haze", (L, W, H + W / 2), (0, 0, (H + W / 2) / 2), _haze_mat(haze), None, "lighting.haze")
        vol.visible_shadow = False

    # Grade and exposure.
    vs = scene.view_settings
    grade = lighting["grade"]
    vs.view_transform = grade.get("view_transform", "AgX")
    looks = {i.identifier for i in vs.bl_rna.properties["look"].enum_items}
    want = grade.get("look", "None")
    vs.look = want if want in looks else ("None" if "None" in looks else vs.look)
    vs.exposure = lighting["exposure"]
    vs.gamma = grade.get("gamma", 1.0)
    # Camera white balance (Kelvin): lamps stay physically warm while the image reads cream, not salmon.
    wb = grade.get("white_balance")
    vs.use_white_balance = wb is not None
    if wb is not None:
        vs.white_balance_temperature = float(wb)
        vs.white_balance_tint = float(grade.get("white_balance_tint", 0.0))
    _hold_fixed_emission(scene)
    _save(out_blend)


def _character_lights(recipe: Recipe, scene, rig: dict[str, Any]) -> None:
    """Each entry: watts, kelvin or color, size, distance, azimuth_deg (from the character's forward toward
    the `toward` world direction), elevation_deg, and `lift` (metres above the eyes the light aims at)."""
    for cid in recipe.characters:
        path = f"characters.{cid}"
        root = bpy.data.objects.get(path)
        objs = [o for o in scene.objects if o.get("dma_path") == path and o.type in ("MESH", "CURVES")]
        eyes = [o for o in objs if o.type == "MESH" and o.name.startswith("eye_") and "_ball" in o.name]
        if root is None or not eyes or not rig:
            continue
        lit = bpy.data.collections.new(f"{path}.lit")  # light-linking receivers, not rendered as a collection
        for o in objs:
            lit.objects.link(o)
        e = sum((o.matrix_world.translation for o in eyes), Vector()) / len(eyes)
        fwd = (root.matrix_world.to_3x3() @ Vector((0, 1, 0))).normalized()
        for name, cfg in sorted(rig.items()):
            if cfg.get("watts", 0) <= 0:
                continue
            side = Vector(cfg.get("toward", (0, -1, 0)))
            side = side - fwd * side.dot(fwd)
            side = side.normalized() if side.length > 1e-6 else Vector((0, 0, 0))
            az, el = math.radians(cfg.get("azimuth_deg", 0.0)), math.radians(cfg.get("elevation_deg", 0.0))
            d = fwd * math.cos(az) + side * math.sin(az)
            d = (d * math.cos(el) + Vector((0, 0, math.sin(el)))).normalized()
            aim = e + Vector((0, 0, cfg.get("lift", 0.0)))
            lt = _light(f"{name}_{cid}", "AREA", cfg.get("color"), cfg["watts"], cfg.get("kelvin"))
            lt.data.shape = "DISK"
            lt.data.size = cfg.get("size", 0.35)
            lt.data.volume_factor = 0.0
            lt.location = aim + d * cfg.get("distance", 0.9)
            lt.rotation_euler = (aim - lt.location).to_track_quat("-Z", "Y").to_euler()
            lt.light_linking.receiver_collection = lit
            if cfg.get("shadow_link", False):
                # Its shadows only from the character itself. Off by default: Cycles shadow linking against
                # millions of hair curve points costs minutes of setup and tens of seconds per sample (5:4:7j).
                lt.light_linking.blocker_collection = lit
            lt["dma_path"] = f"lighting.character_lights.{name}"


def _hold_fixed_emission(scene) -> None:
    """Scale tagged emitters (the painted backdrop) by 2^-exposure so they show their own colours at any exposure."""
    k = 2.0 ** -scene.view_settings.exposure
    for m in bpy.data.materials:
        if not m.node_tree:
            continue
        for n in m.node_tree.nodes:
            if n.get("dma_fixed_emission"):
                if "dma_base_strength" not in n:
                    n["dma_base_strength"] = n.inputs["Strength"].default_value
                n.inputs["Strength"].default_value = n["dma_base_strength"] * k
                for link in n.inputs["Strength"].links:
                    # A glow ramp drives the strength: scale its output instead.
                    src = link.from_node
                    if src.type == "MATH" and src.operation == "MULTIPLY_ADD":
                        if "dma_base" not in src:
                            src["dma_base"] = (src.inputs[1].default_value, src.inputs[2].default_value)
                        b1, b2 = src["dma_base"]
                        src.inputs[1].default_value, src.inputs[2].default_value = b1 * k, b2 * k


def _gpu(cy) -> None:
    """Use Metal (or any GPU) when present; fall back to CPU."""
    prefs = bpy.context.preferences.addons["cycles"].preferences
    for kind in ("METAL", "OPTIX", "CUDA", "HIP", "ONEAPI"):
        try:
            prefs.compute_device_type = kind
        except TypeError:
            continue
        prefs.get_devices()
        devs = [d for d in prefs.devices if d.type == kind]
        if devs:
            for d in prefs.devices:
                d.use = d.type == kind
            cy.device = "GPU"
            return
    cy.device = "CPU"


def render(recipe: Recipe, cam_id: str, quality: str, in_blend: Path, out_png: Path, samples: int | None = None) -> float:
    bpy.ops.wm.open_mainfile(filepath=str(in_blend))
    scene = bpy.context.scene
    scene.camera = add_camera(recipe, cam_id)

    r = recipe.render
    rs = scene.render
    if quality == "preview":
        rs.engine = "BLENDER_EEVEE"
        rs.resolution_x, rs.resolution_y = r.preview_width, r.preview_height
        ee = scene.eevee
        ee.taa_render_samples = samples or r.preview_samples
        for attr, val in (("use_raytracing", True), ("use_shadows", True), ("volumetric_tile_size", "8"), ("volumetric_samples", 48), ("shadow_pool_size", "2048")):
            if hasattr(ee, attr):
                setattr(ee, attr, val)
        # Million-point hair curves re-render into EEVEE's virtual shadow maps every sample (minutes per
        # frame); in previews hair casts no shadow, finals keep it (5:4:8a).
        _CORNEAS.clear()  # materials of a previously opened file are gone
        for ob in scene.objects:
            if ob.type == "CURVES":
                ob.visible_shadow = False
            # The kit's refracting cornea shell shows EEVEE's light probe (the blue sky) and, ray-traced,
            # washes out at the grazing angles of a two-shot; in previews it becomes a clear Fresnel gloss
            # over the iris, keeping its catchlights (5:4:7d kit eyes; finals keep the refracting shell).
            if ob.type == "MESH" and "cornea" in ob.name:
                for i, m in enumerate(ob.data.materials):
                    if m is not None:
                        ob.data.materials[i] = _preview_cornea(m)
        # An animation head's skin (5:4:7k) within EEVEE's attribute budget, as in playblasts (5:4:8b).
        eevee.pack_attributes(scene)
    else:
        rs.engine = "CYCLES"
        rs.resolution_x, rs.resolution_y = r.final_width, r.final_height
        cy = scene.cycles
        cy.samples = samples or r.final_samples
        cy.use_denoising = True
        cy.max_bounces, cy.volume_bounces = 8, 1
        _gpu(cy)
        # Path tracing adds the bounce light EEVEE leaves out; the preset says how much to pull exposure back.
        from ..recipe import load_lighting

        lighting = load_lighting(recipe)
        scene.view_settings.exposure += float(lighting.get("final_exposure_offset", 0.0))
        _hold_fixed_emission(scene)
        grade = lighting.get("grade", {})
        if "final_white_balance" in grade:
            scene.view_settings.use_white_balance = True
            scene.view_settings.white_balance_temperature = float(grade["final_white_balance"])
            scene.view_settings.white_balance_tint = float(grade.get("final_white_balance_tint", scene.view_settings.white_balance_tint))
    rs.resolution_percentage = 100
    rs.image_settings.file_format = "PNG"
    rs.filepath = str(out_png)
    from ..cache import gpu_lock

    with gpu_lock() if rs.engine == "CYCLES" else contextlib.nullcontext():
        t0 = time.perf_counter()
        bpy.ops.render.render(write_still=True)
        return time.perf_counter() - t0


_CORNEAS: dict[str, bpy.types.Material] = {}


def _preview_cornea(m: bpy.types.Material) -> bpy.types.Material:
    """Transparent mixed with a sharp glossy by the cornea's Fresnel (IOR 1.376): no refraction, same highlights."""
    if m.name not in _CORNEAS:
        c = bpy.data.materials.new(f"{m.name}_preview")
        nt = c.node_tree
        nt.nodes.remove(nt.nodes["Principled BSDF"])
        out = nt.nodes["Material Output"]
        tr, gl = nt.nodes.new("ShaderNodeBsdfTransparent"), nt.nodes.new("ShaderNodeBsdfGlossy")
        gl.inputs["Roughness"].default_value = 0.03
        fr = nt.nodes.new("ShaderNodeFresnel")
        fr.inputs["IOR"].default_value = 1.376
        mx = nt.nodes.new("ShaderNodeMixShader")
        nt.links.new(fr.outputs[0], mx.inputs[0])
        nt.links.new(tr.outputs[0], mx.inputs[1])
        nt.links.new(gl.outputs[0], mx.inputs[2])
        nt.links.new(mx.outputs[0], out.inputs["Surface"])
        c.surface_render_method = m.surface_render_method
        _CORNEAS[m.name] = c
    return _CORNEAS[m.name]


def add_camera(recipe: Recipe, cam_id: str) -> bpy.types.Object:
    cam: Camera = recipe.cameras[cam_id]
    data = bpy.data.cameras.new(cam_id)
    data.lens = cam.lens_mm
    data.clip_start, data.clip_end = 0.05, 200
    ob = bpy.data.objects.new(cam_id, data)
    bpy.context.scene.collection.objects.link(ob)
    ob.location = Vector(cam.position)
    ob.rotation_euler = (Vector(cam.look_at) - Vector(cam.position)).to_track_quat("-Z", "Y").to_euler()
    ob["dma_path"] = f"cameras.{cam_id}"
    return ob


def _light(name: str, kind: str, color: str | None, energy: float, kelvin: float | None = None) -> bpy.types.Object:
    d = bpy.data.lights.new(name, kind)
    if kelvin is not None:
        # A real lamp colour temperature; the grade's white balance decides how warm it reads (5:4:6a).
        d.use_temperature = True
        d.temperature = kelvin
        d.color = (1.0, 1.0, 1.0)
    else:
        d.color = P.srgb(color)[:3]
    d.energy = energy
    ob = bpy.data.objects.new(name, d)
    bpy.context.scene.collection.objects.link(ob)
    ob["dma_path"] = f"lighting.{name}"
    return ob


def _haze_mat(haze: dict[str, Any]) -> bpy.types.Material:
    m = bpy.data.materials.new("haze")
    nt = m.node_tree
    nt.nodes.remove(nt.nodes["Principled BSDF"])
    vol = nt.nodes.new("ShaderNodeVolumePrincipled")
    vol.inputs["Density"].default_value = haze["density"]
    vol.inputs["Color"].default_value = P.srgb(haze["color"])
    vol.inputs["Anisotropy"].default_value = haze.get("anisotropy", 0.3)
    nt.links.new(vol.outputs["Volume"], nt.nodes["Material Output"].inputs["Volume"])
    return m


def _save(path: Path) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    bpy.ops.wm.save_as_mainfile(filepath=str(path), compress=True)
