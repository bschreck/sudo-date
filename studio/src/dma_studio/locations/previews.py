"""Implements 5:4:22a.

Preview plates for new date locations: one fal Nano Banana Pro edit per location, drawn in the café plate's flat 2D
style (the plate is the only reference image), with the café's staging: an eye-level view, a small table in the lower
middle, and an empty seat on each side facing the other. Paid calls are ledgered under scene `location_previews` and
refused past its cap. Results are cached by name in WORK, so a rerun only draws what is missing.

Revisions (REVISIONS) are edits of a location's latest plate, saved as `<key>_r<n>.png`; the contact sheet shows
each location's latest plate.

Run: python -m dma_studio.locations.previews WORK STYLE_REF [--only key,key] [--seed N]
"""

from __future__ import annotations

import argparse
import datetime as dt
import io
import json
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

STUDIO = Path(__file__).resolve().parents[3]
LEDGER = STUDIO / "ledger.jsonl"
SCENE = "location_previews"
CAP_USD = 5.0
NB_MODEL = "fal-ai/nano-banana-pro/edit"
NB_USD = 0.15

STYLE = (
    "Use the attached image ONLY as a style reference and draw a completely new place. Match its flat 2D illustration "
    "style exactly: thick, even, dark outlines, flat colours with one soft shadow tone, the same line weight and simple "
    "rounded shapes, warm cozy palette, rich busy detail everywhere (never bare walls or empty space). "
    "Keep its staging: an eye-level view from seated height, a small table in the lower middle of the frame, an empty "
    "seat on the left and an empty seat on the right, turned to face each other across the table, ready for two "
    "characters to be added later. Nobody sits at the table and no person or creature stands near it. "
    "Any visible text must be real, correctly spelled English words, large and legible; use little text. "
    "Wide 16:9 frame.\n\nThe place: "
)

# key -> (label, scene description). Genre and era homages only: no real game, film or show is recreated.
LOCATIONS: dict[str, tuple[str, str]] = {
    "moon_diner": ("Moon Diner", "a chrome 1950s-style diner built on the Moon. A booth table by a huge curved window; "
                   "outside, grey craters and the blue Earth rising over the horizon. Coffee drops and a sugar cube "
                   "float in low gravity above the table, a pie case, a jukebox, neon sign reading MOON DINER."),
    "seabed_dome": ("Seabed Dome Café", "a café inside a glass dome on the ocean floor. Through the curved glass a "
                    "huge gentle whale drifts past, kelp forests, glowing lantern fish and coral. Inside: brass "
                    "portholes, potted ferns, a pastry counter, warm lamps, a small round café table."),
    "tiny_tea": ("Tiny Tea Party", "the pair have shrunk to thumb size at a giant's whimsical Victorian tea party in "
                 "a garden, in the spirit of the original 1865 storybook illustrations (not any film). Their table is "
                 "a small upturned teacup saucer in the lower middle, and two little twig chairs stand right up "
                 "against its rim, one on each side, close together and facing each other like at a small café table. "
                 "Around them tower enormous teapots, a pocket watch, jam tarts, scattered playing cards and a small "
                 "bottle with a paper tag that reads DRINK ME. Giant roses and hedges behind."),
    "adventurers_tavern": ("Adventurers' Tavern", "a cozy fantasy role-playing-game inn. Timber beams, a roaring "
                           "hearth with a small green dragon curled up asleep on the rug, a notice board with a "
                           "parchment headed QUESTS, shelves of glowing potion bottles, shields and maps on the walls, "
                           "a wooden table with two tankards' worth of space."),
    "sky_island": ("Sky Island Picnic", "a picnic on a small floating grassy island high in a bright blue sky, in the "
                   "spirit of colourful 1990s platform video games. Other chunky floating islands drift around, "
                   "waterfalls pour off their edges into clouds, mushrooms and flowers. The table is a wide tree "
                   "stump with a checked picnic cloth and a basket; two smaller stumps as seats."),
    "western_saloon": ("Western Saloon", "an Old West saloon from classic western films. Swinging doors, an upright "
                       "piano, a long polished bar with bottles, wanted-poster style decorations, oil lamps, a big "
                       "window with a red desert sunset and mesas outside, a sign reading SARSAPARILLA 5 CENTS."),
    "talk_show": ("Late-Night Talk Show", "the stage of a classic late-night television talk show. A host desk with a "
                  "mug and a guest couch, a painted city skyline backdrop at night with lit windows, a potted plant, "
                  "studio lights. Treat the desk end and the couch arm as the two facing seats around a small coffee "
                  "table, with an ON AIR sign glowing above."),
    "venice_gondola": ("Venice Gondola at Dusk", "a gondola on a Venice canal at dusk. A small table set between two "
                       "facing cushioned gondola seats, lanterns, a stone bridge, old pastel palazzos with flower "
                       "boxes and striped mooring poles, warm windows reflected in the water."),
    "tokyo_izakaya": ("Tokyo Alley Izakaya", "a tiny izakaya in a narrow Tokyo back alley at night. Red paper "
                      "lanterns, steam from a grill, wooden counter and a small table between two stools, hanging "
                      "noren curtains, menu boards with clear English words RAMEN, YAKITORI, SAKE, potted plants and "
                      "bicycles in the alley."),
    "coral_reef": ("Coral Reef", "a bright, joyful coral reef in the warm style of a big animated family film (an "
                   "original place, no film's characters). Rainbow corals, sea anemones, schools of little fish, sun "
                   "rays through the water, bubbles. The table is a giant open clam shell with a pearl lamp; two "
                   "rounded sponge seats face each other."),
    "bayou": ("Bayou Night", "a magical Louisiana bayou at night in the warm style of a big animated family film (an "
              "original place, no film's characters). Cypress trees with Spanish moss, hundreds of fireflies, a full "
              "moon, a paddle-wheel riverboat lit up in the distance, a little wooden dock with string lights, "
              "lanterns and a small table between two rocking chairs."),
    "spooky_farm": ("Spooky Farmhouse", "a spooky-funny farmhouse kitchen at night, alone in the middle of an empty "
                    "prairie, in the spirit of creepy-cute 1990s TV cartoons (an original place, no show's characters). "
                    "A crooked old kitchen: a small table with a checked tablecloth and a candle, two mismatched wooden "
                    "chairs, a wood stove, an old TV showing static, jars of preserves, a cuckoo clock, dried herbs. "
                    "Through a big window: a flat, empty plain under a huge full moon, a lone bent windmill, a dead "
                    "tree with bats and a faint ghostly glow in the fog. Spooky but cozy: purple and green night "
                    "outside, warm lamp light inside."),
}


# Revisions, each a Nano Banana Pro edit of the location's latest plate that changes only this.
REVISIONS: dict[str, list[str]] = {
    "sky_island": ["Remove the words PICNIC BASKET from the basket; the basket has no lettering at all."],
    "western_saloon": ["Change the sign above the bar so it reads WHISKEY 10 CENTS instead of SARSAPARILLA 5 CENTS, "
                       "in the same sign shape and lettering style, correctly spelled."],
    "coral_reef": ["Replace the small fish with much cuter cartoon reef fish in the warm style of a big animated "
                   "family film: bright orange-and-white striped clownfish, blue tangs, yellow butterflyfish, round "
                   "bodies, big friendly eyes and little smiles, with a few bigger ones swimming near the table. No "
                   "specific film character."],
    "bayou": ["Add friendly, cute bayou critters: a smiling friendly alligator lounging at the water's edge beside "
              "the dock, two frogs on lily pads, a turtle on a log and a raccoon peeking from a cypress tree. Keep "
              "the table and both rocking chairs empty and clear."],
}
EDIT = ("Edit the first image. Keep everything else exactly as it is: the same composition, flat 2D style, outlines, "
        "colours, lettering and the empty table with a seat on each side. The second image is the style reference. "
        "Change only this: ")


def latest(work: Path, key: str) -> Path:
    """The location's newest plate: its last drawn revision, else its first draw."""
    for n in range(len(REVISIONS.get(key, [])), 0, -1):
        if (p := work / f"{key}_r{n}.png").exists():
            return p
    return work / f"{key}.png"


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
                            "element": f"{SCENE}:{name}", "est_usd": est, "model": model, "provider": "fal",
                            "scene": SCENE}, sort_keys=True) + "\n")
    print(f"{name}: {est:.2f} USD ({SCENE} total {total + est:.2f})", flush=True)


def prompt(key: str) -> str:
    return STYLE + LOCATIONS[key][1]


def draw(work: Path, key: str, style_ref: Path, seed: int) -> Path:
    path = work / f"{key}.png"
    if path.exists():
        return path
    from ..providers.fal import FalQueue, data_uri  # network client, imported only when a call is made

    # everything local is checked before the call is ledgered, so a bad path or key never books spend
    text, ref = prompt(key), data_uri(style_ref)
    q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
    _book(key, NB_MODEL, NB_USD)
    res = q.run(NB_MODEL, {"prompt": text, "image_urls": [ref], "num_images": 1,
                           "resolution": "2K", "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
    Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(path)
    (work / f"{key}.txt").write_text(prompt(key) + "\n")
    return path


def revise(work: Path, key: str, style_ref: Path, seed: int) -> Path:
    """Draw every missing revision of `key` in order, each an edit of the one before."""
    path = draw(work, key, style_ref, seed)
    for n, change in enumerate(REVISIONS.get(key, []), 1):
        out = work / f"{key}_r{n}.png"
        if not out.exists():
            from ..providers.fal import FalQueue, data_uri

            text, refs = EDIT + change, [data_uri(path), data_uri(style_ref)]
            q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
            _book(out.stem, NB_MODEL, NB_USD)
            res = q.run(NB_MODEL, {"prompt": text, "image_urls": refs, "num_images": 1, "resolution": "2K",
                                   "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
            Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(out)
            (work / f"{out.stem}.txt").write_text(text + "\n")
        path = out
    return path


def contact(work: Path, keys: list[str], out: Path, cols: int = 3, w: int = 640) -> Path:
    h, band = w * 9 // 16, 40
    rows = (len(keys) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * w, rows * (h + band)), "white")
    d = ImageDraw.Draw(sheet)
    try:
        font = ImageFont.truetype("Helvetica", 26)
    except OSError:
        font = ImageFont.load_default()
    for i, key in enumerate(keys):
        x, y = (i % cols) * w, (i // cols) * (h + band)
        p = latest(work, key)
        if p.exists():
            sheet.paste(Image.open(p).convert("RGB").resize((w, h), Image.LANCZOS), (x, y + band))
        d.text((x + 10, y + 6), f"{i + 1}. {LOCATIONS[key][0]}", fill="black", font=font)
    sheet.save(out, quality=85)
    return out


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser()
    ap.add_argument("work", type=Path)
    ap.add_argument("style_ref", type=Path)
    ap.add_argument("--only", default="")
    ap.add_argument("--seed", type=int, default=7)
    a = ap.parse_args(argv)
    a.work.mkdir(parents=True, exist_ok=True)
    keys = [k for k in a.only.split(",") if k] or list(LOCATIONS)
    if unknown := [k for k in keys if k not in LOCATIONS]:
        raise SystemExit(f"unknown locations: {', '.join(unknown)}")
    if not a.style_ref.is_file():
        raise SystemExit(f"style reference not found: {a.style_ref}")
    for k in keys:
        try:
            revise(a.work, k, a.style_ref, a.seed)
        except Exception as e:  # one failed location must not stop the others
            print(f"{k}: FAILED {e}", flush=True)
    print(contact(a.work, list(LOCATIONS), a.work / "contact.jpg"))


if __name__ == "__main__":
    main()
