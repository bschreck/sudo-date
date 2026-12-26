"""Implements 5:4:20e.

Paid calls for style test take 2: every call is ledgered under `castle_cafe_style_test` and refused if it would take
the test past its cap (4.5 USD, raised from the first budget). Results are cached by name in the work folder.
"""

from __future__ import annotations

import datetime as dt
import io
import json
import tomllib
from pathlib import Path

from PIL import Image

from ..providers import ImageRequest
from ..providers.fal import FalQueue, data_uri
from ..providers.ideogram import Ideogram

STUDIO = Path(__file__).resolve().parents[3]
LEDGER = STUDIO / "ledger.jsonl"
SCENE = "castle_cafe_style_test"
CAP_USD = 5.0
NB_MODEL = "fal-ai/nano-banana-pro/edit"
NB_USD = 0.15
IDEO_SPEED = "QUALITY"


def spent() -> float:
    return sum(json.loads(line).get("est_usd", 0) for line in LEDGER.read_text().splitlines()
               if line.strip() and json.loads(line).get("scene") == SCENE)


def _book(name: str, provider: str, model: str, est: float) -> None:
    total = spent()
    if total + est > CAP_USD + 1e-9:
        raise RuntimeError(f"{name}: {est:.2f} USD would take the style test to {total + est:.2f} USD, past its {CAP_USD} cap")
    with LEDGER.open("a") as f:
        f.write(json.dumps({"at": dt.datetime.now(dt.UTC).isoformat(timespec="seconds"), "cache_key": name,
                            "element": f"style_test:{name}", "est_usd": est, "model": model, "provider": provider,
                            "scene": SCENE}, sort_keys=True) + "\n")
    print(f"{name}: {est:.2f} USD (style test total {total + est:.2f})", flush=True)


def _cfg() -> dict:
    return tomllib.loads((STUDIO / "providers.toml").read_text())


def nano_banana(out: Path, name: str, prompt: str, images: list[Path], aspect: str, seed: int) -> Path:
    path = out / f"{name}.png"
    if path.exists():
        return path
    _book(name, "fal", NB_MODEL, NB_USD)
    q = FalQueue(_cfg()["fal"])
    res = q.run(NB_MODEL, {"prompt": prompt, "image_urls": [data_uri(p) for p in images], "num_images": 1,
                           "resolution": "2K", "output_format": "png", "seed": seed, "aspect_ratio": aspect})
    Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(path)
    (out / f"{name}.txt").write_text(prompt + "\n")
    return path


def ideogram_edit(out: Path, name: str, prompt: str, base: Path, mask: Image.Image, seed: int) -> Path:
    """Masked edit: black in `mask` is repainted."""
    path = out / f"{name}.png"
    if path.exists():
        return path
    ide = Ideogram(_cfg()["ideogram"], {"model": "ideogram-v3", "rendering_speed": IDEO_SPEED})
    buf = io.BytesIO()
    mask.convert("L").save(buf, "PNG")
    req = ImageRequest(element=f"style_test:{name}", prompt=prompt, negative_prompt="", seed=seed, method="edit",
                       base_image=base, mask_png=buf.getvalue())
    _book(name, "ideogram", "ideogram-v3-edit", ide.estimate(req))
    path.write_bytes(ide.generate(req))
    (out / f"{name}.txt").write_text(prompt + "\n")
    return path
