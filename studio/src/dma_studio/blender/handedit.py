"""`studio open` and `studio pull`: hand edits in Blender flow back into the recipe.

Implements 5:4:9, 5:4:9a. Objects carry `dma_path`; pull reads element roots
(placement), lights (lighting overrides), and cameras, and writes only the
recipe paths whose values changed beyond a small tolerance.
"""

from __future__ import annotations

import math
from pathlib import Path
from typing import Any

import bpy
from mathutils import Vector

from ..recipe import Recipe, load_lighting
from . import stage as S

TOL = 1e-3


def open_scene(recipe: Recipe, light_blend: Path, out: Path) -> None:
    """Lit scene plus every recipe camera, saved for hand editing."""
    bpy.ops.wm.open_mainfile(filepath=str(light_blend))
    for cid in recipe.cameras:
        S.add_camera(recipe, cid)
    bpy.context.scene.camera = bpy.data.objects[next(iter(recipe.cameras))]
    S._save(out)


def read_edits(recipe: Recipe, blend: Path) -> dict[str, Any]:
    """Recipe path -> new value for everything that differs from the recipe."""
    bpy.ops.wm.open_mainfile(filepath=str(blend))
    out: dict[str, Any] = {}
    objs = {o.name: o for o in bpy.data.objects}

    for kind, table in (("props", recipe.props), ("characters", recipe.characters)):
        for eid, el in table.items():
            path = f"{kind}.{eid}"
            o = objs.get(path)
            if o is None:
                continue
            pos = [round(v, 4) for v in o.location]
            if _differs(pos, el.position):
                out[f"{path}.position"] = pos
            rot = round(math.degrees(o.rotation_euler.z), 3)
            if abs(rot - el.rotation_deg) > 0.01:
                out[f"{path}.rotation_deg"] = rot
            if kind == "props":
                sc = round(abs(o.scale.x), 4)  # a mirrored prop carries its flip as a negative x scale
                if abs(sc - el.scale) > TOL:
                    out[f"{path}.scale"] = sc

    lighting = load_lighting(recipe)
    env = recipe.environment
    sun = objs.get("sun")
    if sun is not None:
        _light_value(out, "sun.strength", sun.data.energy, lighting["sun"]["strength"])
        _color(out, "sun.color", sun.data.color, lighting["sun"]["color"])
    win = objs.get("window_0")
    if win is not None:
        area = env.window_width * env.window_height
        _light_value(out, "window.strength", win.data.energy / area, lighting["window"]["strength"])
    fill = objs.get("fill")
    if fill is not None:
        _light_value(out, "fill.strength", fill.data.energy / (env.length * env.width * 10), lighting["fill"]["strength"])
    for o in objs.values():
        if o.type == "LIGHT" and o.name.endswith(".light") and o.get("dma_path"):
            kind = _emitter_kind(objs, o["dma_path"])
            cfg = lighting.get("practicals", {}).get(kind)
            if cfg:
                _light_value(out, f"practicals.{kind}.watts", o.data.energy, cfg["watts"])

    for cid, cam in recipe.cameras.items():
        o = objs.get(cid)
        if o is None:
            continue
        pos = [round(v, 4) for v in o.location]
        dist = (Vector(cam.look_at) - Vector(cam.position)).length
        fwd = o.matrix_world.to_quaternion() @ Vector((0, 0, -1))
        look = [round(v, 4) for v in (o.location + fwd * dist)]
        if _differs(pos, cam.position):
            out[f"cameras.{cid}.position"] = pos
        if _differs(look, cam.look_at, 5e-3):
            out[f"cameras.{cid}.look_at"] = look
        if abs(o.data.lens - cam.lens_mm) > 0.01:
            out[f"cameras.{cid}.lens_mm"] = round(o.data.lens, 3)
    return out


def _emitter_kind(objs, path: str) -> str | None:
    e = objs.get(f"{path}.emitter")
    return e.get("dma_emits") if e is not None else None


def _differs(a, b, tol: float = TOL) -> bool:
    return any(abs(x - y) > tol for x, y in zip(a, b))


def _light_value(out: dict, key: str, now: float, preset: float) -> None:
    if abs(now - preset) > max(TOL, abs(preset) * 1e-3):
        out[f"lighting.overrides.{key}"] = round(now, 4)


def _color(out: dict, key: str, now, preset_hex: str) -> None:
    from .prims import srgb

    want = srgb(preset_hex)[:3]
    if any(abs(a - b) > 2e-3 for a, b in zip(now, want)):
        lin = list(now)
        rgb = [(12.92 * c if c <= 0.0031308 else 1.055 * c ** (1 / 2.4) - 0.055) for c in lin]
        out[f"lighting.overrides.{key}"] = "#" + "".join(f"{round(max(0, min(1, c)) * 255):02x}" for c in rgb)
