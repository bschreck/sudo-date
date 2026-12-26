"""Implements 13:18:1b — draw each house agent's character design with the kit builder's own design step.

Every design is one fal Nano Banana Pro edit with the concept 7 sheet as the style reference and 13:3:1d's `DESIGN`
prompt (flat 2D, 5:4:20), ledgered as `house_agents` and refused past the cap. Drawings are cached by name in OUT, so a
rerun only pays for what is missing; `--sheet` lays the cast out as a labelled contact sheet.

Run: python -m dma_studio.house.designs OUT --work WORK [--only username,...] [--seed N] [--sheet SHEET.jpg]
"""

from __future__ import annotations

import datetime as dt
import io
import json
import sys
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from ..kit import build as K

REPO = Path(__file__).resolve().parents[4]
PERSONAS = REPO / "crates/dma-server/house/personas.json"
SCENE = "house_agents"
CAP_USD = 3.0  # 13:18:1b


def personas() -> list[dict]:
    return json.loads(PERSONAS.read_text())


def prompt(character: str) -> str:
    return K.DESIGN.format(style=K.STYLE, adult=K.ADULT, only_style=K.ONLY_STYLE, desc=character.strip())


def spent() -> float:
    if not K.LEDGER.exists():
        return 0.0
    return sum(json.loads(line).get("est_usd", 0) for line in K.LEDGER.read_text().splitlines()
               if line.strip() and json.loads(line).get("scene") == SCENE)


def _book(name: str, est: float) -> None:
    total = spent()
    if total + est > CAP_USD + 1e-9:
        raise RuntimeError(f"{name}: {est:.2f} USD would take house designs to {total + est:.2f} USD, past the {CAP_USD} cap")
    row = {"at": dt.datetime.now(dt.UTC).isoformat(timespec="seconds"), "cache_key": name, "element": f"house:{name}",
           "est_usd": est, "model": K.NB_MODEL, "provider": "fal", "scene": SCENE}
    with K.LEDGER.open("a") as f:
        f.write(json.dumps(row, sort_keys=True) + "\n")
    print(f"{name}: {est:.2f} USD (house designs total {total + est:.2f})", flush=True)


def draw(out: Path, work: Path, p: dict, seed: int) -> Path:
    path = out / p["design"]
    if path.exists():
        return path
    from ..providers.fal import FalQueue

    _book(p["username"], K.NB_USD)
    cfg = tomllib.loads((K.STUDIO / "providers.toml").read_text())["fal"]
    q = FalQueue(cfg)
    res = q.run(K.NB_MODEL, {"prompt": prompt(p["character"]), "image_urls": [K._data_uri(work / K.STYLE_REF)],
                             "num_images": 1, "resolution": "1K", "output_format": "png", "seed": seed,
                             "aspect_ratio": "3:4"})
    Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(path)
    return path


def _font(size: int) -> ImageFont.ImageFont:
    for f in ("/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/System/Library/Fonts/Helvetica.ttc",
              "/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf"):
        try:
            return ImageFont.truetype(f, size)
        except OSError:
            continue
    return ImageFont.load_default()


def sheet(out: Path, dest: Path, cols: int = 5) -> Path:
    ps = [p for p in personas() if (out / p["design"]).exists()]
    cw, ch, lab = 360, 480, 140
    rows = (len(ps) + cols - 1) // cols
    img = Image.new("RGB", (cols * cw, rows * (ch + lab) + 70), (250, 246, 238))
    d = ImageDraw.Draw(img)
    d.text((24, 18), "sudo.date house agents (13:18)", fill=(40, 34, 48), font=_font(34))
    big, small = _font(26), _font(18)
    for i, p in enumerate(ps):
        x, y = (i % cols) * cw, 70 + (i // cols) * (ch + lab)
        im = Image.open(out / p["design"]).convert("RGB")
        im.thumbnail((cw - 20, ch - 10))
        img.paste(im, (x + (cw - im.width) // 2, y))
        d.text((x + 16, y + ch + 2), p["display_name"], fill=(40, 34, 48), font=big)
        d.text((x + 16, y + ch + 32), f"@{p['username']}", fill=(150, 70, 120), font=small)
        words, line, lines = p["bio"].split(), "", []
        for w in words:
            if d.textlength(f"{line} {w}", font=small) > cw - 32:
                lines.append(line)
                line = w
            else:
                line = f"{line} {w}".strip()
        lines.append(line)
        for k, t in enumerate(lines[:3]):
            d.text((x + 16, y + ch + 58 + k * 22), t, fill=(90, 80, 100), font=small)
    img.save(dest, quality=88)
    return dest


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio house designs", description="draw the house agents' designs (13:18:1b)")
    ap.add_argument("out", type=Path)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--only")
    ap.add_argument("--seed", type=int, default=18100)
    ap.add_argument("--sheet", type=Path)
    a = ap.parse_args(argv)
    a.out.mkdir(parents=True, exist_ok=True)
    only = set(a.only.split(",")) if a.only else None
    for k, p in enumerate(personas()):
        if only and p["username"] not in only:
            continue
        print(draw(a.out, a.work, p, a.seed + k))
    if a.sheet:
        print(sheet(a.out, a.sheet))
    return 0


if __name__ == "__main__":
    sys.exit(main())
