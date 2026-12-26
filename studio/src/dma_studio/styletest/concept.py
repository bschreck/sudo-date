"""Relates to 5:4:20e (every paid call is reserved against the style test's cap by `paid._book` before it is made).

Concept sheet: Ada and Bram in the round-2b option-4 outfits in three simpler styles (Ideogram v3, text only).

Run: DMA_GCP_ACCOUNT=<gmail> python -m dma_studio.styletest.concept OUT_DIR [--dry]
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from ..providers import ImageRequest
from ..providers.ideogram import Ideogram
from .paid import _book

STUDIO = Path(__file__).resolve().parents[3]

OUTFITS = (
    "The woman Ada, about 30 years old, an adult woman: short wavy chestnut-brown bob, warm light skin with faint freckles, "
    "a knee-length mustard-ochre shearling coat with cream fleece collar and cuffs, a dusty-pink knit scarf, a grey knit sweater, "
    "dark charcoal leggings, tan ankle boots. "
    "The man Bram, about 32 years old, an adult man, a head taller: short dark-brown swept hair, a trimmed short beard, "
    "a long rust-tan suede shearling coat with cream fleece collar and cuffs, a chunky grey knit scarf, a brown knit vest over a "
    "cream shirt, grey trousers, tall tan leather boots. They stand side by side, smiling, on a plain warm-grey background."
)

STYLES = {
    "toy": (
        "Cute stylised 3D toy figures in the style of a cozy cooking co-op video game: each character about four heads tall, "
        "chunky simple rounded volumes, no fingers, simple mitten hands, large simple oval eyes, small nose, simple smile, "
        "clearly grown-up adult proportions and faces (broad shoulders on him, adult facial features), matte soft plastic and felt "
        "materials, soft studio lighting, full body, front three-quarter view. "
    ),
    "bean": (
        "Cute stylised 3D characters with a simple bean-shaped body: one smooth capsule for head and torso together, short stubby "
        "limbs, mitten hands, simple dot-and-oval eyes, the clothes painted as simple colour shapes on the bean, still clearly adults "
        "(he has a beard, she has adult makeup and hair), matte soft vinyl, soft studio lighting, full body, front view. "
    ),
    "flat2d": (
        "Flat 2D vector illustration for cutout animation: clean bold shapes with a thin dark outline, flat colours with one soft "
        "shadow tone, no gradients, no texture, characters about five heads tall with clearly adult proportions, front view, arms "
        "slightly away from the body, simple hands, large simple eyes with lashes on her, separate clear shapes for head, hair, "
        "torso, arms and legs, like a modern indie 2D animated series. "
    ),
}
NEG = ("child, kid, toddler, baby face, chibi infant, teenager, school uniform, photorealistic, realistic skin, text, watermark, "
       "extra limbs, extra people")
SEEDS = (11, 23)


def main(out: Path, dry: bool = False) -> None:
    out.mkdir(parents=True, exist_ok=True)
    cfg = __import__("tomllib").loads((STUDIO / "providers.toml").read_text())
    ide = Ideogram(cfg["ideogram"], {"model": "ideogram-v3", "rendering_speed": "QUALITY"})
    STUDIO / "ledger.jsonl"
    spent = 0.0
    for style, lead in STYLES.items():
        for seed in SEEDS:
            path = out / f"{style}_s{seed}.png"
            if path.exists():
                continue
            req = ImageRequest(element=f"style_test:{style}_s{seed}", prompt=lead + OUTFITS, negative_prompt=NEG, seed=seed, aspect="4x3")
            est = ide.estimate(req)
            print(f"{req.element}: {est:.2f} USD", flush=True)
            if dry:
                continue
            _book(f"{style}_s{seed}", "ideogram", "ideogram-v3", est)
            path.write_bytes(ide.generate(req))
            spent += est
    print(f"spent {spent:.2f} USD")


def sheet(out: Path, picks: list[tuple[str, str]], title: str, dest: Path, cell_w: int = 640) -> None:
    """A labelled contact sheet of (png name, label) in one row per three."""
    imgs = [Image.open(out / n).convert("RGB") for n, _ in picks]
    cell_h = int(cell_w * 0.75)  # each image fitted into a 4:3 box
    cols = 3
    rows = (len(imgs) + cols - 1) // cols
    pad, head, lab = 16, 70, 34
    W = cols * cell_w + (cols + 1) * pad
    H = head + rows * (cell_h + lab + pad) + pad
    S = Image.new("RGB", (W, H), (22, 22, 22))
    d = ImageDraw.Draw(S)
    try:
        f1 = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 30)
        f2 = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 19)
        f3 = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial.ttf", 16)
    except OSError:
        f1 = f2 = f3 = ImageFont.load_default()
    d.text((pad, 10), title, font=f1, fill=(240, 240, 240))
    d.text((pad, 46), "style test · ideogram-v3 · round 2b option 4 outfits · pick one by number", font=f3, fill=(170, 170, 170))
    for k, (img, (_, label)) in enumerate(zip(imgs, picks)):
        r, c = divmod(k, cols)
        x = pad + c * (cell_w + pad)
        y = head + r * (cell_h + lab + pad)
        k_ = min(cell_w / img.width, cell_h / img.height)
        im = img.resize((int(img.width * k_), int(img.height * k_)), Image.LANCZOS)
        S.paste(im, (x + (cell_w - im.width) // 2, y + (cell_h - im.height) // 2))
        d.text((x + 2, y + cell_h + 6), label, font=f2, fill=(240, 240, 240))
    S.save(dest, quality=82)


if __name__ == "__main__":
    main(Path(sys.argv[1]), dry="--dry" in sys.argv)


# Round 2 of the sheet: an older-reading toy Ada, a truer bean, and Ada alone in flat 2D as the cutout source.
ADULT = ("She has a slimmer oval adult face, mascara lashes, softly defined rose lips and a womanly figure; he has a strong jaw "
         "and broad shoulders; both clearly in their early thirties. ")
ROUND2 = {
    "toy_adult_s31": STYLES["toy"] + ADULT + OUTFITS,
    "bean_s31": ("Cute 3D characters shaped like jelly beans: head and body are ONE smooth rounded bean capsule with no neck and no "
                 "separate head, tiny stubby arms and feet, mitten hands, two simple oval eyes and a small smile drawn on the upper "
                 "part of the bean, the coat and scarf as simple shapes wrapped around the bean. " + ADULT + OUTFITS),
    "flat2d_ada_s41": (STYLES["flat2d"] + "A single character only, standing alone, centred, perfectly front-facing, arms relaxed "
                       "slightly out from the body, mouth closed in a gentle smile, eyes open: " + OUTFITS.split(" The man Bram")[0]
                       .replace("The woman Ada", "Ada") + " Plain flat off-white background. " + ADULT.split(";")[0] + "."),
}


def round2(out: Path) -> None:
    cfg = __import__("tomllib").loads((STUDIO / "providers.toml").read_text())
    ide = Ideogram(cfg["ideogram"], {"model": "ideogram-v3", "rendering_speed": "QUALITY"})
    for name, prompt in ROUND2.items():
        path = out / f"{name}.png"
        if path.exists():
            continue
        req = ImageRequest(element=f"style_test:{name}", prompt=prompt, negative_prompt=NEG + (", second person, two people" if "ada_" in name else ""),
                           seed=int(name.rsplit("s", 1)[1]), aspect="3x4" if "ada_" in name else "4x3")
        est = ide.estimate(req)
        _book(name, "ideogram", "ideogram-v3", est)
        path.write_bytes(ide.generate(req))
        print(name, est, flush=True)


# Flat 2D rig sources: each character alone, three-quarter toward the partner, character-referenced to option 7 (flat2d_s23).
def crop_refs(out: Path) -> dict[str, Path]:
    src = Image.open(out / "flat2d_s23.png").convert("RGB")
    boxes = {"ada": (229, 0, 557, 864), "bram": (558, 0, 924, 864)}
    refs = {}
    for name, box in boxes.items():
        p = out / f"ref7_{name}.png"
        src.crop(box).save(p)
        refs[name] = p
    return refs


RIG_STYLE = ("Flat 2D vector illustration for cutout animation, exactly the same character design and style as the reference: clean "
             "bold flat shapes with a thick dark charcoal outline, flat colours with one soft shadow tone, no gradients, no texture. "
             "A single character alone, full body standing, three-quarter view, arms hanging relaxed and held a little away from "
             "the body so the sleeves and hands are clearly separate from the coat, open simple hands, mouth closed in a gentle "
             "smile, eyes open, plain flat off-white background, clearly an adult in their early thirties. ")
RIG = {
    "rig_ada_s51": ("ada", RIG_STYLE + "Body and face turned toward the right of the image. " + OUTFITS.split(" The man Bram")[0].replace("The woman Ada", "Ada")),
    "rig_bram_s52": ("bram", RIG_STYLE + "Body and face turned toward the left of the image. Bram, " + OUTFITS.split("The man Bram, ")[1].split(" They stand")[0]),
}


def rig_sources(out: Path) -> None:
    cfg = __import__("tomllib").loads((STUDIO / "providers.toml").read_text())
    ide = Ideogram(cfg["ideogram"], {"model": "ideogram-v3", "rendering_speed": "QUALITY"})
    refs = crop_refs(out)
    for name, (who, prompt) in RIG.items():
        path = out / f"{name}.png"
        if path.exists():
            continue
        req = ImageRequest(element=f"style_test:{name}", prompt=prompt, negative_prompt=NEG + ", second person, two people, front view",
                           seed=int(name.rsplit("s", 1)[1]), aspect="3x4", character_refs=(refs[who],))
        est = ide.estimate(req)
        _book(name, "ideogram", "ideogram-v3", est)
        path.write_bytes(ide.generate(req))
        print(name, est, flush=True)
