"""Character fidelity: render candidates on the look-dev stage and compare them with the target.

Implements 5:4:7d. Candidates live under `scenes/<scene>/look/lookdev/<character>/<name>/`
(portrait.png, full.png, candidate.json); the comparison sheet puts the 2D target first.
"""

from __future__ import annotations

import json
import time
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from .recipe import Recipe, scene_dir


def lookdev_dir(recipe: Recipe, cid: str) -> Path:
    return scene_dir(recipe.scene_id) / "look" / "lookdev" / cid


def render_candidate(
    recipe: Recipe, cid: str, name: str, src: Path, turn_deg: float = 0.0, samples: int = 96, note: str = "", usd: float = 0.0, shade: str = "none", eyes: dict | None = None,
    palette: dict | None = None, eye_scale: float = 1.0, shade_settings: dict | None = None,
) -> dict:
    """Render one candidate; `shade` (none, auto, eyes, skin) applies the charshade kit first, `eyes` overrides the eye locator.

    `shade_settings` is the kit's single per-candidate settings dict (charshade.SETTINGS_DEFAULTS); it
    wins over the separate keywords and is recorded in candidate.json so any machine can reproduce it."""
    if shade_settings is not None:
        shade = shade_settings.get("mode", "auto")
    from .blender import lookdev

    out = lookdev_dir(recipe, cid) / name
    prepare = None
    if shade != "none":
        from .blender import charshade
        from .cache import CACHE_DIR

        prepare = charshade.preparer(shade, eyes=eyes, debug_dir=CACHE_DIR / "charshade" / recipe.scene_id / cid / name, palette=palette, eye_scale=eye_scale, settings_=shade_settings)
    t0 = time.perf_counter()
    lookdev.render(src, out, height=recipe.characters[cid].height, face_turn_deg=turn_deg, samples=samples, prepare=prepare)
    from .recipe import STUDIO_ROOT

    try:
        source = str(Path(src).resolve().relative_to(STUDIO_ROOT))  # portable across machines (5:4:3a)
    except ValueError:
        source = str(src)
    meta = {"name": name, "source": source, "note": note, "usd": usd, "shade": shade, **({"shade_settings": shade_settings} if shade_settings else {}), "render_s": round(time.perf_counter() - t0, 1)}
    old = out / "candidate.json"
    if old.exists():
        meta = {**json.loads(old.read_text()), **{k: v for k, v in meta.items() if v or k == "render_s"}}
    old.write_text(json.dumps(meta, indent=2))
    return meta


def _target(recipe: Recipe, cid: str) -> Image.Image:
    from .characters import _reference

    ref, _ = _reference(recipe, recipe.characters[cid])
    return Image.open(ref).convert("RGB")


def _font(size: int):
    for f in ("/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/System/Library/Fonts/Helvetica.ttc"):
        try:
            return ImageFont.truetype(f, size)
        except OSError:
            continue
    return ImageFont.load_default()


def compare(recipe: Recipe, cid: str, names: list[str] | None = None, cell_h: int = 560, max_kb: int = 600) -> Path:
    """One row per view (portrait, full body), one column per candidate, the 2D target first."""
    root = lookdev_dir(recipe, cid)
    cands = names or sorted(p.name for p in root.iterdir() if (p / "portrait.png").exists())
    cell_w = int(cell_h * 0.8)
    pad, head = 10, 70
    cols = 1 + len(cands)
    W = pad + cols * (cell_w + pad)
    H = head + 2 * (cell_h + 34 + pad) + 40
    sheet = Image.new("RGB", (W, H), (22, 22, 22))
    d = ImageDraw.Draw(sheet)
    d.text((pad, 12), f"{recipe.title}: {cid} character fidelity candidates", fill=(240, 240, 240), font=_font(30))
    d.text((pad, 46), "same look-dev stage for every candidate: Cycles, 85 mm portrait and 50 mm three-quarter full body (5:4:7d)", fill=(170, 170, 170), font=_font(18))

    def fit(im: Image.Image, crop_top: float | None = None) -> Image.Image:
        if crop_top is not None:
            w = im.width
            h = int(w / 0.8)
            y0 = int(crop_top * im.height)
            im = im.crop((0, y0, w, min(im.height, y0 + h)))
        k = min(cell_w / im.width, cell_h / im.height)
        im = im.resize((max(1, int(im.width * k)), max(1, int(im.height * k))), Image.LANCZOS)
        bg = Image.new("RGB", (cell_w, cell_h), (40, 40, 40))
        bg.paste(im, ((cell_w - im.width) // 2, (cell_h - im.height) // 2))
        return bg

    tgt = _target(recipe, cid)
    columns = [("2D target", fit(tgt, 0.0), fit(tgt))]
    for n in cands:
        meta = json.loads((root / n / "candidate.json").read_text()) if (root / n / "candidate.json").exists() else {}
        label = n + (f" · {meta['usd']:.2f} USD" if meta.get("usd") else "")
        columns.append((label, fit(Image.open(root / n / "portrait.png").convert("RGB")), fit(Image.open(root / n / "full.png").convert("RGB"))))
    for i, (label, por, full) in enumerate(columns):
        x = pad + i * (cell_w + pad)
        for r, im in enumerate((por, full)):
            y = head + r * (cell_h + 34 + pad)
            sheet.paste(im, (x, y))
            d.text((x + 4, y + cell_h + 6), label, fill=(235, 235, 235), font=_font(20))
    out = root / "compare.jpg"
    sheet.save(root / "compare_large.jpg", quality=92)
    for q in (88, 82, 76, 70, 62):
        sheet.save(out, quality=q, optimize=True, progressive=True)
        if out.stat().st_size < max_kb * 1000:
            break
    else:
        small = sheet.copy()
        small.thumbnail((int(W * 0.75), int(H * 0.75)))
        small.save(out, quality=80, optimize=True)
    return out
