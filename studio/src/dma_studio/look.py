"""`studio look`: target-look option rounds and contact sheets.

Implements 5:4:3b (generated options stay pinned in scene.lock), 5:4:4, 5:4:4a,
5:4:10, 5:4:10a.
"""

from __future__ import annotations

import io
from pathlib import Path

from PIL import Image, ImageDraw

from . import cache, contact, ledger
from .providers import ImageRequest, PlannedCall, image_provider
from .recipe import LookOption, Recipe, panel_lines, scene_dir

GROUPS = {"environment": ("16x9", "Environment options"), "characters": ("3x4", "Character pair options")}


def _opts(recipe: Recipe, rnd: str, group: str) -> list[LookOption]:
    r = recipe.look.rounds[rnd]
    return r.environment_options if group == "environment" else r.character_options


def image_path(key: str) -> Path:
    return cache.stage_dir("concept", key) / "image.png"


def plan(recipe: Recipe, rnd: str, groups: list[str]) -> list[PlannedCall]:
    prov = image_provider()
    lock = cache.read_lock(recipe.scene_id)
    r = recipe.look.rounds[rnd]
    negative = ", ".join([*recipe.style.negative, *r.negative])
    calls = []
    for g in groups:
        brief = r.environment_brief if g == "environment" else r.character_brief
        for i, opt in enumerate(_opts(recipe, rnd, g)):
            element = f"look.{rnd}.{g}.{opt.id}"
            refs = {"base": _pinned(lock, opt.base), "style": [_pinned(lock, s) for s in opt.style_refs]}
            if opt.method == "edit":
                prompt = opt.prompt  # an edit describes only the masked regions
            else:
                prompt = f"{recipe.style.prefix()} {brief}. {opt.prompt}."
            req = ImageRequest(
                element=element,
                prompt=prompt,
                negative_prompt=negative,
                seed=r.seed + i,
                aspect=GROUPS[g][0],
                style_refs=tuple(image_path(k) for k in refs["style"]),
                method=opt.method,
                base_image=image_path(refs["base"]) if refs["base"] else None,
                image_weight=opt.image_weight,
            )
            tree = {
                "prompt": prompt,
                "negative": negative if opt.method != "edit" else "",
                "aspect": req.aspect,
                "method": opt.method,
                "image_weight": opt.image_weight,
                "mask": opt.mask,
                "text_panels": [{**t.model_dump(mode="json"), "lines": panel_lines(recipe, t)} for t in opt.text_panels],
            }
            upstream = [k for k in [refs["base"], *refs["style"]] if k]
            name, model = ("local", "text-overlay-v1") if opt.method == "overlay" else (prov.name, prov.model)
            key = cache.stage_key("concept", tree, upstream, name, model, req.seed)
            if element in lock and cache.has("concept", lock[element]["concept"]):
                key = lock[element]["concept"]  # pinned: regenerate only on explicit regen
            cost = 0.0 if opt.method == "overlay" else prov.estimate(req)
            calls.append(PlannedCall(name, model, element, cost, key, req))
    return calls


def _pinned(lock: dict, ref: str | None) -> str | None:
    if ref is None:
        return None
    rnd, group, oid = ref.split(".")
    entry = lock.get(f"look.{rnd}.{group}.{oid}")
    if not entry or not cache.has("concept", entry["concept"]):
        raise RuntimeError(f"look option {ref} has not been generated yet; run its round first")
    return entry["concept"]


def mask_png(base: Path, boxes) -> bytes:
    """Black = region to edit (Ideogram edit convention), white = keep."""
    w, h = Image.open(base).size
    m = Image.new("L", (w, h), 255)
    d = ImageDraw.Draw(m)
    for x0, y0, x1, y1 in boxes:
        d.rectangle([x0 * w, y0 * h, x1 * w, y1 * h], fill=0)
    buf = io.BytesIO()
    m.save(buf, "PNG")
    return buf.getvalue()


FONT_DIRS = ("/System/Library/Fonts/Supplemental", "/System/Library/Fonts", "/Library/Fonts")


def overlay(base: Path, panels, recipe: Recipe) -> bytes:
    """Paint real text panels onto the base image, supersampled for clean edges (5:4:4b)."""
    from PIL import ImageFilter, ImageFont

    im = Image.open(base).convert("RGB")
    W, H = im.size
    ss = 4
    for p in panels:
        x0, y0, x1, y1 = round(p.box[0] * W), round(p.box[1] * H), round(p.box[2] * W), round(p.box[3] * H)
        region = im.crop((x0, y0, x1, y1)).resize(((x1 - x0) * ss, (y1 - y0) * ss), Image.LANCZOS)
        if p.fill:
            region = Image.new("RGB", region.size, p.fill)
        d = ImageDraw.Draw(region)
        lh = p.line_height * H * ss
        font = _font(p.font, round(lh * 0.8))
        y = lh * 0.35
        for line in panel_lines(recipe, p):
            d.text((lh * 0.3, y), line, fill=p.color, font=font)
            y += lh
        region = region.filter(ImageFilter.GaussianBlur(ss * 0.35)).resize((x1 - x0, y1 - y0), Image.LANCZOS)
        im.paste(region, (x0, y0))
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return buf.getvalue()


def _font(name: str, size: int):
    from PIL import ImageFont

    for d in FONT_DIRS:
        for ext in (".ttc", ".ttf"):
            try:
                return ImageFont.truetype(f"{d}/{name}{ext}", size)
            except OSError:
                continue
    raise RuntimeError(f"font {name!r} not found")


def run(recipe: Recipe, rnd: str, groups: list[str], dry_run: bool, approve_over_cap: bool) -> list[Path]:
    if rnd not in recipe.look.rounds:
        raise RuntimeError(f"no look round {rnd!r}; known: {', '.join(recipe.look.rounds)}")
    calls = plan(recipe, rnd, groups)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve_over_cap, recipe=recipe)
    print(f"round {rnd}: {len(calls)} options, {len(todo)} to generate, estimated {total:.2f} USD (cap {recipe.budget.per_run_usd:.2f})")
    for c in calls:
        state = "cached" if c not in todo else f"{c.est_usd:.2f} USD"
        print(f"  {c.element:<44} {c.request.method:<8} seed={c.request.seed} {state}")
    if dry_run:
        return []
    prov = image_provider()
    lock = cache.read_lock(recipe.scene_id)
    opts = {f"look.{rnd}.{g}.{o.id}": o for g in groups for o in _opts(recipe, rnd, g)}
    for c in todo:
        req = c.request
        if req.method == "overlay":
            img = overlay(req.base_image, opts[c.element].text_panels, recipe)
        else:
            if req.method == "edit":
                from dataclasses import replace

                req = replace(req, mask_png=mask_png(req.base_image, opts[c.element].mask))
            img = prov.generate(req)
            ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        (d / "image.png").write_bytes(_to_png(img))
        (d / "prompt.txt").write_text(req.prompt + "\n")
        cache.commit("concept", c.cache_key)
        cache.write_lock(recipe.scene_id, {c.element: {"concept": c.cache_key}})
        print(f"  generated {c.element}")
    cache.write_lock(recipe.scene_id, {**cache.scene_keys(recipe), **{c.element: {"concept": c.cache_key} for c in calls}})
    return [_sheet(recipe, rnd, g, [c for c in calls if c.element.startswith(f"look.{rnd}.{g}.")]) for g in groups]


def _to_png(data: bytes) -> bytes:
    buf = io.BytesIO()
    Image.open(io.BytesIO(data)).save(buf, "PNG")
    return buf.getvalue()


def _sheet(recipe: Recipe, rnd: str, group: str, calls: list[PlannedCall]) -> Path:
    opts = _opts(recipe, rnd, group)
    if any(o.zoom for o in opts):
        return _zoom_sheet(recipe, rnd, group, opts, calls)
    panels = [
        (f"{i}. {opt.label}", Image.open(image_path(c.cache_key)))
        for i, (opt, c) in enumerate(zip(_opts(recipe, rnd, group), calls), start=1)
    ]
    suffix = "" if rnd == "r1" else f"_{rnd}"
    out = scene_dir(recipe.scene_id) / "look" / f"{group}_options{suffix}.jpg"
    model = calls[0].model if calls else ""
    title = f"{recipe.title}: {GROUPS[group][1]} (round {rnd[1:]})"
    cols = 4 if panels and panels[0][1].height > panels[0][1].width else 2
    return contact.sheet(panels, title, f"studio look · {model} · pick one by number", out, cols=cols, cell_w=380 if cols == 4 else 760)


def _zoom_sheet(recipe: Recipe, rnd: str, group: str, opts: list[LookOption], calls: list[PlannedCall]) -> Path:
    """One row per option: the full image, then each zoom box enlarged (for checking detail such as text)."""
    rows = []
    for i, (opt, c) in enumerate(zip(opts, calls), start=1):
        im = Image.open(image_path(c.cache_key)).convert("RGB")
        w, h = im.size
        row_h = 420
        full = im.resize((round(w * row_h / h), row_h), Image.LANCZOS)
        crops = []
        for x0, y0, x1, y1 in opt.zoom:
            cr = im.crop((round(x0 * w), round(y0 * h), round(x1 * w), round(y1 * h)))
            crops.append(cr.resize((round(cr.width * row_h / cr.height), row_h), Image.LANCZOS))
        canvas = Image.new("RGB", (full.width + sum(cr.width + 12 for cr in crops), row_h), contact.BG)
        canvas.paste(full, (0, 0))
        x = full.width + 12
        for cr in crops:
            canvas.paste(cr, (x, 0))
            x += cr.width + 12
        rows.append((f"{i}. {opt.label}", canvas))
    suffix = "" if rnd == "r1" else f"_{rnd}"
    out = scene_dir(recipe.scene_id) / "look" / f"{group}_options{suffix}.jpg"
    title = f"{recipe.title}: {GROUPS[group][1]} (round {rnd[1:]})"
    width = max(r[1].width for r in rows)
    return contact.sheet(rows, title, f"studio look · {calls[0].model} · full image, then enlarged details", out, cols=1, cell_w=min(width, 1500))
