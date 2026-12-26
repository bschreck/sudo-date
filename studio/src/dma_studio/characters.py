"""`studio character`: character sheets, then image-to-3D with auto-rig.

Implements 5:4:7, 5:4:7a, 5:4:3b (variants and pick), 5:4:10, 5:4:10a.
"""

from __future__ import annotations

import io
import json
from pathlib import Path

from PIL import Image

from . import cache, contact, ledger
from .providers import ImageRequest, PlannedCall, config, image_provider
from .recipe import Character, Recipe, scene_dir

SHEET_ASPECT = "16x9"
SHEET_PROMPT = (
    "Character turnaround sheet of ONE adult character, shown three times side by side at the same scale on a "
    "plain light grey background: on the left a front view, in the middle a three-quarter view, on the right a "
    "side profile view. Full body from head to toe in every view, feet visible. Neutral A-pose: standing straight, "
    "arms held down and slightly away from the body at about 30 degrees, hands open and relaxed, feet slightly "
    "apart, neutral friendly expression. Identical outfit, hair and proportions in all three views. No text, no "
    "labels. Character: {text}"
)

FRONT_PROMPT = (
    "Full-body front view of ONE adult character standing alone, centred, on a plain light grey studio background, "
    "head to toe with both feet visible and space around the figure. Relaxed A-pose: arms held straight down and "
    "slightly away from the body, both hands fully visible beside the thighs, open and relaxed with five clearly "
    "separated fingers. Same face, hair, and outfit as the reference character. Neutral friendly expression. "
    "No text, no labels, no props. Character: {text}"
)


def _sheet_request(recipe: Recipe, cid: str, ch: Character, variant: int, ref: Path | None) -> ImageRequest:
    prompt = f"{recipe.style.prefix()} {SHEET_PROMPT.format(text=ch.sheet_text())}"
    neg = ", ".join([*recipe.style.negative, "child", "teenager", "chibi", "big head", "toy", "multiple characters", "two people"])
    return ImageRequest(
        element=f"characters.{cid}",
        prompt=prompt,
        negative_prompt=neg,
        seed=ch.seed * 100 + variant,
        aspect=SHEET_ASPECT,
        character_refs=(ref,) if ref else (),
    )


def _reference(recipe: Recipe, ch: Character) -> tuple[Path | None, str | None]:
    """Crop the person from the chosen look option; returns (path, upstream key)."""
    if not ch.reference:
        return None, None
    lock = cache.read_lock(recipe.scene_id)
    entry = lock.get(f"look.{ch.reference}")
    if not entry or not cache.has("concept", entry["concept"]):
        raise RuntimeError(f"reference look option {ch.reference} has not been generated")
    im = Image.open(cache.stage_dir("concept", entry["concept"]) / "image.png").convert("RGB")
    if ch.reference_box:
        x0, y0, x1, y1 = ch.reference_box
        im = im.crop((round(x0 * im.width), round(y0 * im.height), round(x1 * im.width), round(y1 * im.height)))
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), entry["concept"]


def plan_sheets(recipe: Recipe, only: list[str] | None) -> list[PlannedCall]:
    prov = image_provider()
    calls = []
    for cid, ch in recipe.characters.items():
        if only and cid not in only:
            continue
        ref, ref_key = _reference(recipe, ch)
        for v in range(1, ch.variants + 1):
            req = _sheet_request(recipe, cid, ch, v, ref)
            tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect, "reference_box": ch.reference_box}
            key = cache.stage_key("concept", tree, [ref_key] if ref_key else [], prov.name, prov.model, req.seed)
            calls.append(PlannedCall(prov.name, prov.model, f"characters.{cid}.sheet{v}", prov.estimate(req), key, req))
    return calls


def run_sheets(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool) -> Path | None:
    calls = plan_sheets(recipe, only)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"character sheets: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    for c in calls:
        print(f"  {c.element:<32} seed={c.request.seed} {'cached' if c not in todo else f'{c.est_usd:.2f} USD'}")
    if dry_run:
        return None
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        buf = io.BytesIO()
        Image.open(io.BytesIO(img)).save(buf, "PNG")
        (d / "image.png").write_bytes(buf.getvalue())
        (d / "prompt.txt").write_text(c.request.prompt + "\n")
        cache.commit("concept", c.cache_key)
        print(f"  generated {c.element}")
    _pin_sheets(recipe, calls)
    panels = [(c.element.replace("characters.", "").replace(".sheet", " · variant "), Image.open(cache.stage_dir("concept", c.cache_key) / "image.png")) for c in calls]
    out = scene_dir(recipe.scene_id) / "look" / "character_sheets.jpg"
    return contact.sheet(panels, f"{recipe.title}: character sheets", "front · three-quarter · side, A-pose · pick one variant per character", out, cols=2, cell_w=760)


def _pin_sheets(recipe: Recipe, calls: list[PlannedCall]) -> None:
    lock = cache.read_lock(recipe.scene_id)
    upd: dict[str, dict[str, str]] = {}
    for c in calls:
        cid, v = c.element.split(".")[1], c.element.split(".")[2]
        upd.setdefault(f"characters.{cid}", dict(lock.get(f"characters.{cid}", {})))[f"concept.{v}"] = c.cache_key
    cache.write_lock(recipe.scene_id, upd)


def plan_isolate(recipe: Recipe, only: list[str] | None) -> list[PlannedCall]:
    from dataclasses import replace

    prov = image_provider()
    calls = []
    for cid, ch in recipe.characters.items():
        if (only and cid not in only) or not ch.isolate_mask:
            continue
        ref, ref_key = _reference(recipe, ch)
        req = ImageRequest(
            element=f"characters.{cid}.isolated",
            prompt="Plain smooth light grey studio background, empty, soft even lighting, nothing else",
            negative_prompt="",
            seed=ch.seed * 100 + 50,
            method="edit",
            base_image=ref,
        )
        tree = {"prompt": req.prompt, "mask": ch.isolate_mask, "reference_box": ch.reference_box}
        key = cache.stage_key("concept", tree, [ref_key], prov.name, prov.model, req.seed)
        from .look import mask_png

        req = replace(req, mask_png=mask_png(ref, ch.isolate_mask))
        calls.append(PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req))
    return calls


def run_isolate(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool) -> None:
    calls = plan_isolate(recipe, only)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"isolate: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    if dry_run:
        return
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        buf = io.BytesIO()
        Image.open(io.BytesIO(img)).save(buf, "PNG")
        (d / "image.png").write_bytes(buf.getvalue())
        cache.commit("concept", c.cache_key)
        print(f"  generated {c.element}")
    lock = cache.read_lock(recipe.scene_id)
    for c in calls:
        el = c.element.rsplit(".", 1)[0]
        entry = dict(lock.get(el, {}))
        entry["concept.isolated"] = c.cache_key
        cache.write_lock(recipe.scene_id, {el: entry})


def plan_fronts(recipe: Recipe, only: list[str] | None) -> list[PlannedCall]:
    """Clean full-body front views, character-referenced to the isolated crop (5:4:7a)."""
    prov = image_provider()
    lock = cache.read_lock(recipe.scene_id)
    calls = []
    for cid, ch in recipe.characters.items():
        if (only and cid not in only) or ch.mesh_source != "front":
            continue
        iso = lock.get(f"characters.{cid}", {}).get("concept.isolated")
        if not iso or not cache.has("concept", iso):
            raise RuntimeError(f"characters.{cid}: run `studio character <scene> isolate` first")
        ref = cache.stage_dir("concept", iso) / "image.png"
        for v in range(1, ch.variants + 1):
            req = ImageRequest(
                element=f"characters.{cid}.front{v}",
                prompt=f"{recipe.style.prefix()} {FRONT_PROMPT.format(text=ch.sheet_text())}",
                negative_prompt=", ".join([*recipe.style.negative, "child", "chibi", "big head", "cropped", "hands in pockets", "hidden hands", "two people"]),
                seed=ch.seed * 100 + 60 + v,
                aspect="3x4",
                character_refs=(ref,),
            )
            tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect}
            key = cache.stage_key("concept", tree, [iso], prov.name, prov.model, req.seed)
            calls.append(PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req))
    return calls


def run_fronts(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool) -> Path | None:
    calls = plan_fronts(recipe, only)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"front views: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    if dry_run or not calls:
        return None
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        buf = io.BytesIO()
        Image.open(io.BytesIO(img)).save(buf, "PNG")
        (d / "image.png").write_bytes(buf.getvalue())
        cache.commit("concept", c.cache_key)
        print(f"  generated {c.element}")
    _pin_sheets(recipe, calls)
    panels = [(c.element.replace("characters.", "").replace(".front", " · variant "), Image.open(cache.stage_dir("concept", c.cache_key) / "image.png")) for c in calls]
    out = scene_dir(recipe.scene_id) / "look" / "character_fronts.jpg"
    return contact.sheet(panels, f"{recipe.title}: character front views", "A-pose, open hands · set characters.<id>.pick to choose", out, cols=len(panels), cell_w=520)


def square(path: Path) -> Path:
    im = Image.open(path).convert("RGB")
    side = max(im.size)
    sq = Image.new("RGB", (side, side), im.getpixel((4, 4)))
    sq.paste(im, ((side - im.width) // 2, (side - im.height) // 2))
    buf = io.BytesIO()
    sq.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png")


def front_view(sheet: Path) -> Path:
    """Left third of a sheet, padded to a square on the sheet's background colour."""
    im = Image.open(sheet).convert("RGB")
    third = im.crop((0, 0, im.width // 3, im.height))
    side = max(third.size)
    bg = im.getpixel((4, 4))
    sq = Image.new("RGB", (side, side), bg)
    sq.paste(third, ((side - third.width) // 2, 0))
    buf = io.BytesIO()
    sq.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png")


def plan_meshes(recipe: Recipe, only: list[str] | None) -> list[PlannedCall]:
    from .providers.fal import FalCharacterMesh

    cfg = config()
    prov = FalCharacterMesh(cfg["fal"], cfg["character_mesh"])
    lock = cache.read_lock(recipe.scene_id)
    calls = []
    for cid, ch in recipe.characters.items():
        if only and cid not in only:
            continue
        if ch.mesh_source == "isolated":
            sheet_key = lock.get(f"characters.{cid}", {}).get("concept.isolated")
            if not sheet_key or not cache.has("concept", sheet_key):
                raise RuntimeError(f"characters.{cid}: run `studio character <scene> isolate` first")
            img = square(cache.stage_dir("concept", sheet_key) / "image.png")
            view = "isolated"
        elif ch.mesh_source == "front":
            if not ch.pick:
                raise RuntimeError(f"characters.{cid}.pick is not set; choose a front view first")
            sheet_key = lock.get(f"characters.{cid}", {}).get(f"concept.front{ch.pick}")
            if not sheet_key or not cache.has("concept", sheet_key):
                raise RuntimeError(f"characters.{cid}: front view {ch.pick} has not been generated")
            img = square(cache.stage_dir("concept", sheet_key) / "image.png")
            view = "front"
        else:
            if not ch.pick:
                raise RuntimeError(f"characters.{cid}.pick is not set; choose a sheet variant first")
            sheet_key = lock.get(f"characters.{cid}", {}).get(f"concept.sheet{ch.pick}")
            if not sheet_key or not cache.has("concept", sheet_key):
                raise RuntimeError(f"characters.{cid}: sheet variant {ch.pick} has not been generated")
            img = front_view(cache.stage_dir("concept", sheet_key) / "image.png")
            view = "front-third"
        tree = {"view": view, "height": ch.height, "pose": "a-pose"}
        if ch.mesh_polycount:
            tree["polycount"] = ch.mesh_polycount
        key = cache.stage_key("mesh", tree, [sheet_key], prov.name, prov.model, ch.seed)
        calls.append(PlannedCall(prov.name, prov.model, f"characters.{cid}", prov.estimate(), key, (img, ch.height, ch.seed, sheet_key, ch.mesh_polycount)))
    return calls


def run_meshes(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool) -> None:
    from .providers.fal import FalCharacterMesh

    calls = plan_meshes(recipe, only)
    todo = [c for c in calls if not cache.has("mesh", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"character meshes: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    for c in calls:
        print(f"  {c.element:<24} {c.model} {'cached' if c not in todo else f'{c.est_usd:.2f} USD'}")
    if dry_run:
        return
    cfg = config()
    prov = FalCharacterMesh(cfg["fal"], cfg["character_mesh"])
    lock = cache.read_lock(recipe.scene_id)
    for c in calls:
        img, height, seed, sheet_key, polycount = c.request
        if c in todo:
            files = prov.image_to_rigged(img, height, seed, polycount)
            ledger.record(c, recipe.scene_id)
            d = cache.prepare("mesh", c.cache_key)
            for name, data in files.items():
                (d / (name if name.endswith(".json") else f"{name}.glb")).write_bytes(data)
            (d / "front.png").write_bytes(img.read_bytes())
            cache.commit("mesh", c.cache_key)
            print(f"  generated {c.element}")
        entry = dict(lock.get(c.element, {}))
        entry.update({"concept": sheet_key, "mesh": c.cache_key})
        cache.write_lock(recipe.scene_id, {c.element: entry})


def rigged_glb(recipe: Recipe, cid: str) -> Path | None:
    """The generated, rigged mesh for a character, if one is pinned in scene.lock."""
    entry = cache.read_lock(recipe.scene_id).get(f"characters.{cid}", {})
    k = entry.get("mesh")
    if k and cache.has("mesh", k):
        p = cache.stage_dir("mesh", k) / "rigged_character_glb.glb"
        return p if p.exists() else None
    return None


def result_summary(recipe: Recipe, cid: str) -> dict:
    entry = cache.read_lock(recipe.scene_id).get(f"characters.{cid}", {})
    p = cache.stage_dir("mesh", entry["mesh"]) / "result.json"
    return json.loads(p.read_text()) if p.exists() else {}
