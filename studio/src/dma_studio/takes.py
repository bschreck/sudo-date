"""`studio render`: run the stage graph and write a numbered take.

Implements 5:4:3, 5:4:3a, 5:4:8, 5:4:8a.
"""

from __future__ import annotations

import shutil
import time
from pathlib import Path

import tomlkit
from PIL import Image

from . import cache, contact
from .recipe import Recipe, load_lighting, recipe_path, scene_dir


def next_take(scene: str) -> Path:
    root = scene_dir(scene) / "takes"
    root.mkdir(exist_ok=True)
    nums = [int(p.name) for p in root.iterdir() if p.is_dir() and p.name.isdigit()]
    d = root / f"{(max(nums) + 1) if nums else 1:04d}"
    d.mkdir()
    return d


def ensure_lit(recipe: Recipe) -> tuple[Path, dict[str, float]]:
    """Run assemble and light if their keys are not cached; return the lit .blend."""
    from .blender import stage as S

    keys = cache.scene_keys(recipe)
    ka, kl = keys["scene"]["assemble"], keys["scene"]["light"]
    timings: dict[str, float] = {}
    if not cache.has("assemble", ka):
        t0 = time.perf_counter()
        S.assemble(recipe, cache.prepare("assemble", ka) / "scene.blend")
        cache.commit("assemble", ka)
        timings["assemble"] = time.perf_counter() - t0
    if not cache.has("light", kl):
        t0 = time.perf_counter()
        S.light(recipe, load_lighting(recipe), cache.stage_dir("assemble", ka) / "scene.blend", cache.prepare("light", kl) / "scene.blend")
        cache.commit("light", kl)
        timings["light"] = time.perf_counter() - t0
    return cache.stage_dir("light", kl) / "scene.blend", timings


def run(recipe: Recipe, quality: str, cameras: list[str] | None, dry_run: bool, samples: int | None = None) -> Path | None:
    scene = recipe.scene_id
    keys = cache.scene_keys(recipe)
    cams = cameras or list(recipe.cameras)
    unknown = set(cams) - set(recipe.cameras)
    if unknown:
        raise RuntimeError(f"unknown cameras: {', '.join(sorted(unknown))}")
    ka, kl = keys["scene"]["assemble"], keys["scene"]["light"]
    lock_keys = keys
    if samples is not None:  # a sample override is a different render result
        keys = {**keys, **{f"cameras.{c}": {f"render.{quality}": cache.stage_key("render", {"samples": samples}, [keys[f"cameras.{c}"][f"render.{quality}"]])} for c in cams}}
    plan = [("assemble", ka), ("light", kl)] + [("render", keys[f"cameras.{c}"][f"render.{quality}"]) for c in cams]
    for stage, k in plan:
        print(f"  {stage:<9} {k[:12]}  {'cached' if cache.has(stage, k) else 'run'}")
    if dry_run:
        return None

    from .blender import stage as S  # imports bpy

    _, timings = ensure_lit(recipe)
    images: dict[str, Path] = {}
    for c in cams:
        kr = keys[f"cameras.{c}"][f"render.{quality}"]
        if not cache.has("render", kr):
            secs = S.render(recipe, c, quality, cache.stage_dir("light", kl) / "scene.blend", cache.prepare("render", kr) / "image.png", samples)
            (cache.stage_dir("render", kr) / "seconds.txt").write_text(f"{secs:.2f}\n")
            cache.commit("render", kr)
            timings[f"render.{c}"] = secs
        images[c] = cache.stage_dir("render", kr) / "image.png"

    take = next_take(scene)
    shutil.copy(recipe_path(scene), take / "recipe.toml")
    cache.write_lock(scene, lock_keys)
    shutil.copy(scene_dir(scene) / "scene.lock", take / "scene.lock")
    (take / "cameras").mkdir()
    vignette = float(load_lighting(recipe).get("grade", {}).get("vignette", 0.0))
    for c, p in images.items():
        out = take / "cameras" / f"{c}.png"
        if vignette > 0:
            _vignette(p, out, vignette)
            images[c] = out
        else:
            shutil.copy(p, out)
    meta = tomlkit.document()
    meta["quality"] = quality
    meta["lighting_preset"] = recipe.lighting.preset
    meta["cameras"] = cams
    meta["seconds"] = {k: round(v, 2) for k, v in timings.items()}
    (take / "take.toml").write_text(tomlkit.dumps(meta))
    sheet = _sheet(recipe, take, images, quality)
    print(f"take {take.name}: {sheet}")
    for k, v in timings.items():
        print(f"  {k}: {v:.1f}s")
    return take


def _sheet(recipe: Recipe, take: Path, images: dict[str, Path], quality: str) -> Path:
    panels = [(recipe.cameras[c].label or c, Image.open(p)) for c, p in images.items()]
    look = _target_look(recipe)
    size = panels[0][1].size
    panels.append(("Target look", look if look is not None else contact.placeholder(size, "target look not chosen yet")))
    preset = recipe.lighting.preset.replace("_", " ")
    return contact.sheet(
        panels,
        f"{recipe.title}: take {take.name}",
        f"studio render · {quality} · lighting: {preset}",
        take / "contact.jpg",
        cell_w=640,
    )


def _target_look(recipe: Recipe) -> Image.Image | None:
    """The chosen environment look option (`look.chosen.environment = "r3.environment.<id>"`)."""
    chosen = recipe.look.chosen.get("environment")
    if not chosen:
        return None
    entry = cache.read_lock(recipe.scene_id).get(f"look.{chosen}")
    if not entry or not cache.has("concept", entry["concept"]):
        return None
    return Image.open(cache.stage_dir("concept", entry["concept"]) / "image.png")


def _vignette(src: Path, dst: Path, strength: float) -> None:
    """Darken the frame toward its corners (the grade's `vignette`, 0..1), as a lens and a graded film would (5:4:6b)."""
    im = Image.open(src).convert("RGB")
    w, h = im.size
    small = Image.new("L", (64, 36))
    px = small.load()
    for j in range(36):
        for i in range(64):
            dx, dy = (i + 0.5) / 32 - 1, (j + 0.5) / 18 - 1
            r = min(1.0, (dx * dx + dy * dy) / 2) ** 1.2
            px[i, j] = round(255 * (1 - strength * r))
    mask = small.resize((w, h), Image.BILINEAR)
    Image.composite(im, Image.new("RGB", (w, h)), mask).save(dst)
