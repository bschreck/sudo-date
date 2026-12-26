"""Implements 13:3:2a.

Style-direction sheet for the ten default characters: each direction is one Ideogram v3 image of a trio (masculine,
feminine, gender-neutral) of original, not-really-human adult characters in a flat 2D style the kit builder can rig.
Every paid call is ledgered under scene `default_cast` and refused if it would pass the 5 USD cap.

Run: DMA_GCP_ACCOUNT=<gmail> python -m dma_studio.cast.concept OUT_DIR [--round2] [--dry] [--sheet]
"""

from __future__ import annotations

import datetime as dt
import json
import sys
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

from ..providers import ImageRequest
from ..providers.ideogram import Ideogram

STUDIO = Path(__file__).resolve().parents[3]
LEDGER = STUDIO / "ledger.jsonl"
SCENE = "default_cast"
CAP_USD = 5.0
STYLE_REF = STUDIO / "scenes" / "default_cast" / "style_ref_concept7.png"
SEEDS = (11, 23)

ROW = ("Three different original characters standing side by side in a row with space between them, full body head to "
       "feet, facing the viewer, arms relaxed a little away from the body, simple four-finger hands, calm friendly closed-"
       "mouth smiles, on a plain flat off-white background. All three are clearly grown-up adults in their thirties: tall "
       "adult proportions about five and a half heads tall, long legs, defined shoulders and waists, smallish calm eyes, "
       "grown-up clothes. ")
CAFE_LINE = ("Flat 2D vector illustration for cutout animation, the same line and colour style as the reference: thick even "
             "dark charcoal outlines, flat colours with one soft shadow tone, no gradients, no texture, clean separate shapes "
             "for head, torso, arms and legs. ")

# key: (label, one-line pitch, style lead, the three characters left to right, uses the concept 7 style reference)
DIRECTIONS: dict[str, tuple[str, str, str, str, bool]] = {
    "animal_folk": (
        "Café animal folk", "animal heads on grown-up bodies, in the café's exact line style",
        CAFE_LINE,
        "Left, clearly masculine: a broad-shouldered brown bear man with a short chin ruff, in a cable-knit sweater and a "
        "corduroy jacket. Centre, clearly feminine: a slender red fox woman with long lashes, rose lips and gold hoop earrings, "
        "in a wrap dress and a long cardigan. Right, gender-neutral: a tall grey heron person with round glasses, in an "
        "oversized turtleneck and wide trousers. ",
        True),
    "soft_monsters": (
        "Soft monsters", "original fuzzy creatures with horns and tails, café line style",
        CAFE_LINE,
        "Left, clearly masculine: a tall lavender monster with small curved horns, tiny tusks and a strong jaw, in a denim "
        "jacket and boots. Centre, clearly feminine: a mint-green fluffy monster woman with curled ram horns, long lashes and "
        "a heart-shaped face, in a blouse and a high-waisted skirt. Right, gender-neutral: a slim tangerine monster with one "
        "eye, two soft antennae and a long tail, in a long raincoat. ",
        True),
    "retro_robots": (
        "Retro robots", "1950s tin robots, screen-print colours",
        "Flat 2D mid-century screen-print illustration: thick even dark outlines, a limited palette of teal, tomato red, "
        "mustard and cream, flat colours with one soft shadow tone, no gradients, slight retro charm, clean separate shapes. ",
        "Left, clearly masculine: a boxy chrome robot gentleman with a moustache-shaped speaker grille, a square jaw, a bow "
        "tie and a sport coat. Centre, clearly feminine: a sleek rounded robot lady with antenna earrings, painted lips and "
        "an hourglass body, in an A-line dress. Right, gender-neutral: a tall cylinder robot with an old TV-screen face "
        "showing two simple eyes and a smile, in a knitted scarf and a cardigan. ",
        False),
    "spirit_folk": (
        "Spirit folk", "elemental beings (stone, moon, flame), storybook gouache flat",
        "Flat 2D storybook illustration in gouache-flat colours: thick even dark outlines, flat colours with one soft shadow "
        "tone and a gentle glow shape, no gradients, no texture, clean separate shapes. ",
        "Left, clearly masculine: a tall craggy stone man with a mossy beard and a wide chest, in a flannel shirt and work "
        "trousers. Centre, clearly feminine: a moon woman with pale glowing skin, long flowing hair shaped like a crescent of "
        "night sky with stars, in an elegant midnight-blue gown. Right, gender-neutral: a slender being whose head is a "
        "calm living candle flame with a simple face, in a cream linen suit. ",
        False),
    "garden_folk": (
        "Garden folk", "plant people (cactus, tulip, mushroom), café line style",
        CAFE_LINE,
        "Left, clearly masculine: a tall broad cactus man with a strong jaw, a small pink flower on his head and a short "
        "beard of spines, in a rolled-sleeve shirt and suspenders. Centre, clearly feminine: a tulip woman with layered red "
        "petal hair framing her face, lashes and rose lips, in a green sundress. Right, gender-neutral: a slim person with a "
        "wide spotted mushroom cap for a head, in a long trench coat and a scarf. ",
        True),
    "space_visitors": (
        "Space visitors", "friendly aliens, bold geometric sticker style",
        "Flat 2D bold geometric sticker illustration: very thick even dark outlines, simple geometric shapes, flat bright "
        "colours with one soft shadow tone, no gradients, no texture, clean separate shapes. ",
        "Left, clearly masculine: a tall cobalt-blue alien man with three eyes, a broad chest and a square chin, in a bomber "
        "jacket. Centre, clearly feminine: a coral-pink alien woman with fin-shaped ears, long lashes and star earrings, in a "
        "fitted jumpsuit. Right, gender-neutral: a pale translucent jelly-like alien with two glowing antenna tips, in a "
        "turtleneck and wide trousers. ",
        False),
}
NEG = ("child, kid, toddler, baby, baby face, chibi, big head, oversized eyes, teenager, school uniform, human, human face, "
       "photorealistic, 3D render, gradient, texture, text, letters, watermark, extra limbs, extra people, more than three "
       "characters, copyrighted character, mascot")


# Round 2 (round 1 came out too humanoid and not cute enough): chunky non-human body shapes, sticker-cute,
# with adulthood carried by outfits, props and demeanour instead of human proportions. No style reference (concept 7's
# human figures pulled round 1 toward people).
CUTE = ("Flat 2D kawaii sticker illustration for cutout animation: thick even dark charcoal outlines, flat colours with one "
        "soft shadow tone, no gradients, no texture. Three different original cute characters standing side by side in a row "
        "with space between them, full body, facing the viewer, on a plain flat off-white background. Each is a NON-HUMAN "
        "creature with one simple chunky rounded body shape (no human torso, no human face, no human hair, no long legs), about "
        "two heads tall, stubby little feet, two short arms with simple round mitten hands, small dot eyes and a tiny mouth. "
        "They are cute but clearly grown-ups, shown through relaxed confident adult demeanour, grown-up outfits and grown-up "
        "accessories, never babies or children. ")
ROUND2: dict[str, tuple[str, str, str]] = {
    "mochi_critters": ("Mochi critters", "round squishy animal blobs",
        "Left, clearly masculine: a round grey cat blob with a little moustache, a knitted tie and a flat cap, holding a coffee "
        "cup. Centre, clearly feminine: a round peach bunny blob with long ears, long lashes, red lipstick and pearl earrings, "
        "a tiny handbag on her arm. Right, gender-neutral: a round green frog blob with round glasses, a striped scarf and a "
        "tote bag of books. "),
    "plush_monsters": ("Plush monsters", "fuzzy round monsters, horns and one eye",
        "Left, clearly masculine: a round fuzzy blue monster with two small horns, a big bushy brow and a bow tie on a vest. "
        "Centre, clearly feminine: a round fuzzy pink monster with curly ram horns, long lashes, lipstick and a flower in her "
        "fur, wearing a little scarf. Right, gender-neutral: a round fuzzy yellow one-eyed monster with a single antenna, a "
        "beanie and a cardigan. "),
    "cafe_food": ("Café food folk", "a coffee cup, a macaron and a dumpling with faces",
        "Left, clearly masculine: a chunky coffee mug character with a foam moustache, a tiny fedora and a striped tie. "
        "Centre, clearly feminine: a round pink macaron character with long lashes, blush, lipstick and a ribbon bow and "
        "pearl necklace. Right, gender-neutral: a plump steamed dumpling character with round glasses, a beret and a small "
        "messenger bag. "),
    "pocket_bots": ("Pocket bots", "small round robots with screen faces",
        "Left, clearly masculine: a squat round chrome robot with a moustache shown on its little screen face, a bow tie and "
        "a briefcase. Centre, clearly feminine: an egg-shaped white robot with a heart antenna, lashes on her screen face, "
        "pink cheeks and a pearl necklace. Right, gender-neutral: a round teal robot with a single camera eye, a knitted "
        "scarf and a houseplant in its hands. "),
    "cozy_spirits": ("Cozy spirits", "a ghost, a cloud and a little flame",
        "Left, clearly masculine: a soft white ghost with a thick moustache, a newsboy cap and a tweed blazer. Centre, clearly "
        "feminine: a fluffy pink cloud with lashes, rosy lips, a raindrop earring and a tiny sun hat. Right, gender-neutral: "
        "a little orange flame spirit with calm sleepy eyes, round glasses and a tiny teacup. "),
    "jelly_aliens": ("Jelly aliens", "round space blobs with antennae",
        "Left, clearly masculine: a round blue jelly alien with three eyes, a goatee-shaped tuft and a little leather jacket. "
        "Centre, clearly feminine: a round lilac jelly alien with star-tipped antennae, long lashes, glossy lips and hoop "
        "earrings. Right, gender-neutral: a round mint jelly alien with one big calm eye, a turtleneck collar and a "
        "camera on a strap. "),
}
NEG2 = NEG.replace("chibi, big head, oversized eyes, ", "huge sparkly eyes, ") + ", human body, human legs, humanoid, person"


def requests2() -> list[tuple[str, ImageRequest]]:
    return [(f"r2_{k}_s{seed}", ImageRequest(element=f"{SCENE}:r2_{k}_s{seed}", prompt=CUTE + chars, negative_prompt=NEG2,
                                             seed=seed, aspect="16x9"))
            for k, (_, _, chars) in ROUND2.items() for seed in SEEDS]


def spent() -> float:
    if not LEDGER.exists():
        return 0.0
    return sum(json.loads(line).get("est_usd", 0) for line in LEDGER.read_text().splitlines()
               if line.strip() and json.loads(line).get("scene") == SCENE)


def _book(name: str, model: str, est: float) -> None:
    total = spent()
    if total + est > CAP_USD + 1e-9:
        raise RuntimeError(f"{name}: {est:.2f} USD would take {SCENE} to {total + est:.2f} USD, past its {CAP_USD} cap")
    with LEDGER.open("a") as f:
        f.write(json.dumps({"at": dt.datetime.now(dt.UTC).isoformat(timespec="seconds"), "cache_key": name,
                            "element": f"{SCENE}:{name}", "est_usd": est, "model": model, "provider": "ideogram",
                            "scene": SCENE}, sort_keys=True) + "\n")
    print(f"{name}: {est:.2f} USD ({SCENE} total {total + est:.2f})", flush=True)


def requests() -> list[tuple[str, ImageRequest]]:
    out = []
    for key, (_, _, lead, chars, ref) in DIRECTIONS.items():
        for seed in SEEDS:
            name = f"{key}_s{seed}"
            out.append((name, ImageRequest(element=f"{SCENE}:{name}", prompt=lead + ROW + chars, negative_prompt=NEG,
                                           seed=seed, aspect="16x9", style_refs=(STYLE_REF,) if ref else ())))
    return out


def main(out: Path, dry: bool = False, rnd: int = 1) -> None:
    out.mkdir(parents=True, exist_ok=True)
    cfg = tomllib.loads((STUDIO / "providers.toml").read_text())
    ide = Ideogram(cfg["ideogram"], {"model": "ideogram-v3", "rendering_speed": "QUALITY"})
    todo = [(n, r) for n, r in (requests2() if rnd == 2 else requests()) if not (out / f"{n}.png").exists()]
    total = sum(ide.estimate(r) for _, r in todo)
    print(f"{len(todo)} images, {total:.2f} USD estimated; {SCENE} spent so far {spent():.2f} of {CAP_USD}", flush=True)
    if dry:
        return
    for name, req in todo:
        _book(name, "ideogram-v3", ide.estimate(req))
        (out / f"{name}.png").write_bytes(ide.generate(req))
        (out / f"{name}.txt").write_text(req.prompt + "\n")
    sheet(out, out / ("directions_sheet_r2.jpg" if rnd == 2 else "directions_sheet.jpg"), rnd)


def _font(size: int, bold: bool = False):
    for p in (f"/System/Library/Fonts/Supplemental/Arial{' Bold' if bold else ''}.ttf",
              f"/usr/share/fonts/truetype/dejavu/DejaVuSans{'-Bold' if bold else ''}.ttf"):
        try:
            return ImageFont.truetype(p, size)
        except OSError:
            continue
    return ImageFont.load_default()


def sheet(out: Path, dest: Path, rnd: int = 1, cell_w: int = 560) -> None:
    """Rows of directions, two seeds side by side, labelled with a number and the pitch."""
    cell_h = int(cell_w * 9 / 16)
    pad, head, lab = 14, 74, 30
    table = {k: (v[0], v[1]) for k, v in (ROUND2 if rnd == 2 else DIRECTIONS).items()}
    keys = list(table)
    prefix = "r2_" if rnd == 2 else ""
    cols = 2 * 2  # two directions per row, two seeds each
    rows = (len(keys) + 1) // 2
    W = cols * cell_w + (cols + 1) * pad + pad
    H = head + rows * (cell_h + lab + pad) + pad
    S = Image.new("RGB", (W, H), (22, 22, 22))
    d = ImageDraw.Draw(S)
    d.text((pad, 10), f"Default characters: style directions{' (round 2, cuter)' if rnd == 2 else ''}", font=_font(30, True), fill=(240, 240, 240))
    d.text((pad, 48), "each image left to right: masculine · feminine · gender-neutral · two seeds per direction · pick by number",
           font=_font(16), fill=(170, 170, 170))
    for k, key in enumerate(keys):
        label, pitch = table[key]
        r, half = divmod(k, 2)
        y = head + r * (cell_h + lab + pad)
        x0 = pad + half * (2 * cell_w + 2 * pad + pad)
        for j, seed in enumerate(SEEDS):
            p = out / f"{prefix}{key}_s{seed}.png"
            if not p.exists():
                continue
            img = Image.open(p).convert("RGB")
            s = min(cell_w / img.width, cell_h / img.height)
            im = img.resize((int(img.width * s), int(img.height * s)), Image.LANCZOS)
            x = x0 + j * (cell_w + pad)
            S.paste(im, (x + (cell_w - im.width) // 2, y + (cell_h - im.height) // 2))
        d.text((x0 + 2, y + cell_h + 5), f"{k + 1}. {label}: {pitch}", font=_font(18, True), fill=(240, 240, 240))
    q = 85
    while True:
        S.save(dest, quality=q)
        if dest.stat().st_size < 600_000 or q <= 50:
            break
        q -= 7


if __name__ == "__main__":
    r = 2 if "--round2" in sys.argv else 1
    if "--sheet" in sys.argv:
        o = Path(sys.argv[1])
        sheet(o, o / ("directions_sheet_r2.jpg" if r == 2 else "directions_sheet.jpg"), r)
    else:
        main(Path(sys.argv[1]), dry="--dry" in sys.argv, rnd=r)
