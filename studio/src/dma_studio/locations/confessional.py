"""Implements 14:2:1x: a scene's confessional set, the reality-TV confessional nook just off it.

One fal Nano Banana Pro edit of the scene's own plate (its camera, style and table kept, so the renderer's drawn table
still hides the seated figure's lap) stages the set for the left seat: `scenes/confessional-<scene>-0/bg_flat.png`.
The right seat's set is its mirror with the centred porthole and sign put back unmirrored (no second paid call):
`scenes/confessional-<scene>-1/bg_flat.png`. Each also becomes the site still
`crates/dma-site/assets/scenes/confessional-<scene>-<seat>-{400,800}.webp`. Paid calls are ledgered under
`confessional_sets` (5:4:10a) and refused past `--cap`; a set already in WORK is never redrawn (move
it under `rejected/` to redraw at another seed).

Run: python -m dma_studio.locations.confessional WORK SCENE [--seed N] [--cap USD] [--site DIR]
"""

from __future__ import annotations

import argparse
import io
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

from . import scenes as L

SCENE = "confessional_sets"
CAP_USD = 3.0  # up to 3 USD for the first set and its date's two clips

EDIT = (
    "Redraw the attached image as this place's confessional booth: a small private back room just off it, where one "
    "guest at a time talks to the camera alone, reality-TV style. Keep its exact camera height, perspective, distance "
    "and framing, and its flat 2D illustration style: the same thick even dark outlines, flat colours with one soft "
    "shadow tone, no gradients, no texture. Keep the round table across the bottom middle of the frame exactly where "
    "it is and the same size, bare, with nothing on it. Keep the seat on the left exactly as it is, the same size and "
    "in the same place, its tall back centred at about 30% of the frame's width, empty, ready for one character to "
    "be drawn sitting in it. There is no other seat: the right half of the room is empty floor and wall. "
    "Nobody is in the room and no person or creature appears anywhere. Any visible text must be real, correctly "
    "spelled English words, large and legible, and stay whole inside the frame. Wide 16:9 frame."
)

# scene -> what its confessional nook looks like. The porthole or window and the sign sit centred between 40% and 60%
# of the width, so the right seat's mirror can put them back unmirrored (`CENTRE`).
SETS: dict[str, str] = {
    "moon-diner": (
        "The room is a cosy riveted brushed-steel back room of the Moon Diner, a little closer than the diner, in "
        "dimmer, intimate light. The left seat is one red padded booth seat with a tall back, like the diner's. Centred "
        "high in the back wall is one round porthole window showing the blue Earth rising over grey craters, and "
        "directly above it, small and centred at the very top of the frame, a pink neon sign reading CONFESSIONAL in "
        "the same style as the diner's MOON DINER sign. On the right, a heavy red velvet curtain hangs drawn back at "
        "the frame's right edge and a small round studio light on a tripod glows just inside it. The only lettering "
        "is the CONFESSIONAL sign; it and the porthole stay between 40% and 60% of the frame's width."
    ),
}

# The centred box (fractions of the frame) that the right seat's mirror takes back from the left seat's set unmirrored.
CENTRE = (0.36, 0.0, 0.64, 0.62)


def slug(scene: str, seat: int) -> str:
    return f"confessional-{scene}-{seat}"


def plate(work: Path, scene: str, seat: int) -> Path:
    return work / "scenes" / slug(scene, seat) / "bg_flat.png"


def mirror(left: Image.Image, box: tuple[float, float, float, float] = CENTRE, feather: int = 24) -> Image.Image:
    """The right seat's set: `left` mirrored, with the centred `box` taken back from `left` as it is, feathered in."""
    w, h = left.size
    out = left.transpose(Image.FLIP_LEFT_RIGHT)
    x0, y0, x1, y1 = round(box[0] * w), round(box[1] * h), round(box[2] * w), round(box[3] * h)
    mask = Image.new("L", left.size, 0)
    ImageDraw.Draw(mask).rectangle([x0 + feather, y0, x1 - feather, y1 - feather], fill=255)
    mask = mask.filter(ImageFilter.GaussianBlur(feather / 2))
    return Image.composite(left, out, mask)


def stills(src: Path, site: Path, name: str) -> list[Path]:
    """The site's 400 and 800 px wide WebP stills of a set."""
    im = Image.open(src).convert("RGB")
    out = []
    for wd in (400, 800):
        p = site / f"{name}-{wd}.webp"
        im.resize((wd, round(wd * im.height / im.width)), Image.LANCZOS).save(p, "WEBP", quality=82, method=6)
        out.append(p)
    return out


def draw(work: Path, scene: str, seed: int, cap: float) -> list[Path]:
    """Both seats' sets of `scene`: the left drawn once (a paid edit), the right its mirror."""
    if scene not in SETS:
        raise SystemExit(f"no confessional set described for {scene}")
    left = plate(work, scene, 0)
    if not left.exists():
        from ..providers.fal import FalQueue, data_uri  # network client, imported only when a call is made

        src = L.plate_path(work, scene)
        text = f"{EDIT}\n\nThe confessional booth: {SETS[scene]}"
        q = FalQueue(tomllib.loads((L.STUDIO / "providers.toml").read_text())["fal"])
        L.book(f"{slug(scene, 0)}.seed{seed}", cap, scene=SCENE)
        res = q.run(L.NB_MODEL, {"prompt": text, "image_urls": [data_uri(src)], "num_images": 1, "resolution": "2K",
                                 "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
        left.parent.mkdir(parents=True, exist_ok=True)
        Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(left)
        (left.parent / "bg_flat.txt").write_text(f"seed {seed}, an edit of {src.relative_to(work)}\n{text}\n")
        L.staging_sheet(left, left.parent / "staging.jpg")
    right = plate(work, scene, 1)
    right.parent.mkdir(parents=True, exist_ok=True)
    mirror(Image.open(left).convert("RGB")).save(right)
    (right.parent / "bg_flat.txt").write_text(f"the mirror of {left.relative_to(work)}, its centre {CENTRE} kept\n")
    L.staging_sheet(right, right.parent / "staging.jpg")
    return [left, right]


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(prog="studio locations confessional")
    ap.add_argument("work", type=Path, help="the date renderer's art folder (5:4:20)")
    ap.add_argument("scene", help="the scene whose confessional set to make, e.g. moon-diner")
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--cap", type=float, default=CAP_USD, help="USD confessional_sets may reach in all")
    ap.add_argument("--site", type=Path, default=None, help="also write the site stills here (assets/scenes)")
    a = ap.parse_args(argv)
    for seat, p in enumerate(draw(a.work, a.scene, a.seed, a.cap)):
        print(p, flush=True)
        if a.site:
            for s in stills(p, a.site, slug(a.scene, seat)):
                print(s, flush=True)


if __name__ == "__main__":
    main()
