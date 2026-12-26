"""Implements 5:4:23b, 5:4:23g, 5:4:23h.

Full date-scene plates: one fal Nano Banana Pro edit per location of the café's `bg_flat.png` alone, redrawn as the
location (its preview description and a staging note) with the café's composition, table and seats kept, so the
renderer (5:4:23a) can seat the two characters and draw its table exactly where it does in the café. The preview
plate is not sent: an edit given one returns its camera and staging unchanged (the pilot, 2026-12-08). `STAGING` notes what a preview got wrong and names the signs to redraw
correctly spelled. Paid calls are ledgered under scene `location_scenes` and refused past its cap; a plate already in
WORK is never redrawn (move it under `rejected/` to redraw it at another seed).

Run: python -m dma_studio.locations.scenes WORK PREVIEWS STAGING_REF [--only slug,slug] [--seed N] [--cap USD]
     python -m dma_studio.locations.scenes WORK - - --fix slug   (one local fix of a plate, `PLATE_FIXES`)
"""

from __future__ import annotations

import argparse
import datetime as dt
import io
import json
import tomllib
from pathlib import Path

from PIL import Image, ImageDraw

from . import previews as P

STUDIO = P.STUDIO
LEDGER = P.LEDGER
SCENE = "location_scenes"
CAP_USD = 12.0  # 2 USD for the pilot, then 5.60 in all, then 12 in all
NB_MODEL, NB_USD = P.NB_MODEL, P.NB_USD

# Where the renderer puts things on the 1280x720 frame (take3.TABLE and the café still of 5:4:20d).
TABLE = {"c": (640, 582), "r": (462, 60)}
FIGURES = {"ada": (180, 70, 620, 600), "bram": (690, 70, 1110, 600)}

EDIT = (
    "Redraw the attached image as a different place, keeping its exact composition, camera height, perspective, "
    "distance and framing, and its flat 2D illustration style: the same thick even dark outlines, flat colours with "
    "one soft shadow tone, no gradients, no texture. Keep its staging exactly: the round table across the bottom "
    "middle of the frame stays in the same place and at the same size and becomes the new place's table, with "
    "nothing on it unless the place names it; the big wing armchair on the left becomes the new place's left seat, "
    "the same size and in the same place, its tall back rising behind where a sitter's shoulders will be; and a "
    "matching seat stands on the right, mirrored, the same size, its tall back rising on the right half of the "
    "frame. The seat backs are centred at about 30% and 70% of the frame's width, each about a quarter of the "
    "frame wide, so they stand right behind the two sitters, never pushed out to the frame's edges. "
    "Both seats are close to the table, turned to face each other across it, and empty, ready for two adult "
    "characters to be drawn sitting in them later. Everything else (the windows, walls, pillars, plants, shelves "
    "and the view) is replaced by the new place, richly dressed with its props, never bare walls or empty space. "
    "Nobody sits at the table and no person or creature stands near it. Any visible text must be real, correctly "
    "spelled English words, large and legible, and every sign and poster stays whole inside the frame. The two "
    "characters' heads and shoulders will cover the upper two thirds of the frame from 15% to 45% and from 60% to "
    "88% of its width, so every sign and every piece of lettering sits only in the top middle, between 45% and 60% "
    "of the width and above 40% of the height, or wholly inside the outer 12% at the left or right edge, and "
    "nowhere else. Wide 16:9 frame."
)

# slug -> (preview key, what to fix or keep). Slugs are the render catalog's (dma_studio.date.scenes).
STAGING: dict[str, tuple[str, str]] = {
    "moon-diner": ("moon_diner", 'Keep the huge curved window with the grey craters and the blue Earth rising, the jukebox and the pie case. The only lettering is the neon sign reading MOON DINER, small, centred at the very top of the frame and no wider than a fifth of it; no posters with words. The two seats are red padded booth benches whose tall backs stand right behind the two sitters, facing each other across the table.'),
    "seabed-dome": ("seabed_dome", 'Keep the glass dome with the whale outside, the portholes and the pastry counter. The only lettering is one sign reading DEEP SEA CAFE, small, centred at the very top of the frame and no wider than a fifth of it. The two seats are upholstered café armchairs.'),
    "tiny-tea": ("tiny_tea", "The table is a small upturned white china saucer, and the two seats are twig chairs with tall woven backs standing on the grass at each side of it, each as big as the reference's wing armchair, so their backs rise high behind the two sitters. Keep the towering teapots, the pocket watch, the jam tarts, the playing cards and the giant roses, and a small bottle at the far right edge with a paper tag reading DRINK ME; no other lettering."),
    "adventurers-tavern": ("adventurers_tavern", "Keep the hearth with the small green dragon asleep on the rug, "
                           "the potion shelves and the notice board headed QUESTS. The two seats are high-backed "
                           "wooden tavern chairs."),
    "sky-island": ("sky_island", "The tree stumps were not real seats: replace the two seat stumps with two "
                   "wooden garden chairs with backs, and make the table a small round table with the checked "
                   "picnic cloth and the basket. Keep the floating islands, waterfalls, clouds, mushrooms and "
                   "flowers. No lettering anywhere."),
    "western-saloon": ("western_saloon", 'Keep the swinging doors, the upright piano, the bar of bottles, the oil lamps and the sunset window. The only lettering is one sign reading WHISKEY 10 CENTS, small, centred at the very top of the frame and no wider than a fifth of it; the wanted posters have pictures but no words. The two seats are wooden saloon chairs with backs.'),
    "talk-show": ("talk_show", "The host desk and couch were not facing seats: put a small round coffee table in "
                  "the middle of the set and two matching guest armchairs facing each other across it, with the "
                  "host desk moved to the back. Keep the night skyline backdrop, the studio lights, the plants, the "
                  "sign reading ON AIR and the sign reading LATE NIGHT."),
    "venice-gondola": ("venice_gondola", "Keep the canal, the bridge, the lanterns, the palazzos and the mooring "
                       "poles. The two seats are the gondola's cushioned seats with backs, facing each other. No "
                       "lettering anywhere."),
    "tokyo-izakaya": ("tokyo_izakaya", "Keep the lanterns, the noren, the grill steam and the signs reading "
                      "IZAKAYA, RAMEN, YAKITORI and SAKE. The two seats are wooden chairs with low backs."),
    "coral-reef": ("coral_reef", "The sponges were not real seats: make the two seats rounded coral armchairs with tall backs. The table is the giant clam shell with the pearl lamp, sized like the reference's table. Keep the cute cartoon fish, the corals and the sun rays. The only lettering is one sign reading SUNKEN GARDEN, small, centred at the very top of the frame and no wider than a fifth of it."),
    "bayou": ("bayou", "Keep the moon, the fireflies, the moss, the riverboat, the alligator, the frogs, the turtle "
              "and the raccoon, and the sign reading BAYOU DREAMS. The two seats are the rocking chairs."),
    "spooky-farm": ("spooky_farm", "Keep the window with the moon, the windmill and the ghost, the wood stove, the "
                    "TV of static, the cuckoo clock and the sign reading GHOSTLY GOODIES. The two seats are the "
                    "mismatched wooden chairs."),
}


def prompt(slug: str) -> str:
    key, note = STAGING[slug]
    return f"{EDIT}\n\nThe new place: {P.LOCATIONS[key][1]}\n\nStaging for this place: {note}"


def book(name: str, cap: float, est: float = NB_USD, ledger: Path | None = None, scene: str = SCENE) -> None:
    """Ledger one paid call (5:4:10a), refused before it is made when it would pass the cap."""
    led = ledger or LEDGER
    total = sum(json.loads(x).get("est_usd", 0) for x in (led.read_text().splitlines() if led.exists() else [])
                if x.strip() and json.loads(x).get("scene") == scene)
    if total + est > cap + 1e-9:
        raise RuntimeError(f"{name}: {est:.2f} USD would take {scene} to {total + est:.2f} USD, past its {cap} cap")
    with led.open("a") as f:
        f.write(json.dumps({"at": dt.datetime.now(dt.UTC).isoformat(timespec="seconds"), "cache_key": name,
                            "element": f"{scene}:{name}", "est_usd": est, "model": NB_MODEL, "provider": "fal",
                            "scene": scene}, sort_keys=True) + "\n")
    print(f"{name}: {est:.2f} USD ({scene} total {total + est:.2f})", flush=True)


# slug -> changes, each a Nano Banana Pro edit of the scene's current plate alone (the old one moved under rejected/).
# The Moon Diner's rollout revision came back unchanged and was redrawn instead (kept as rejected/seed10.r1.png).
# The launch-gate fixes (5:4:23g) remove what the drawn table cannot hide and move signs out of the head zones.
_BARE_TABLE = ("becomes a bare round wooden table with a plain brown wood top and a plain wood edge, on one central "
               "pedestal leg, at exactly the same place and size, with nothing on it and nothing hanging below its "
               "edge. Where anything hung below the table, continue the floor and the background as around it.")
REVISIONS: dict[str, list[str]] = {
    "western-saloon": ["The wanted poster at the left edge of the frame is cut off by the edge: remove all lettering "
                       "from that poster, leaving only its picture."],
    "moon-diner": ["Remove the brown coffee splash with its flying droplets and the white sugar cube that float in "
                   "mid-air in the middle of the frame, above the table. Where they were, continue the window's "
                   "grey lunar surface and craters exactly as they look around them."],
    "coral-reef": ["Remove the big glowing pearl that sits on the clam-shell table, and its glow. The open clam shell "
                   "stays exactly as it is, empty. Where the pearl was, continue the corals, the sea and the sun "
                   "rays behind it exactly as they look around it."],
    "sky-island": ["Remove the picnic basket and the red and white checked cloth from the round table: the table "
                   + _BARE_TABLE + " Its top is exactly where the cloth-covered top is now, as wide and as low in "
                   "the frame, its back edge no higher than the cloth's."],
    "spooky-farm": ["Remove the red and white checked tablecloth and the candle in its candlestick from the round "
                    "table: the table " + _BARE_TABLE],
    "bayou": ["Move the wooden sign reading BAYOU DREAMS from the left of the dock up to the very top of the "
              "frame: it hangs small from a branch, centred horizontally, just left of the moon, its top close to "
              "the frame's top edge but whole inside the frame, the same sign with the same lettering. There is "
              "only one such sign: the sign and its two posts by the dock on the left are gone, and where they "
              "were the trees, the moss, the fireflies and the water continue exactly as around them."],
    "talk-show": ["Move the neon sign reading ON AIR from the left of the frame to hang directly below the LATE "
                  "NIGHT sign, centred under it, the same size and style. Where it was, continue the night skyline "
                  "and the studio lights exactly as around it."],
    "seabed-dome": ["Move the sign reading DEEP SEA CAFE a little lower, the same size and lettering, so a clear "
                    "strip of the dome's frame shows above it and its top no longer touches the top of the frame."],
    "venice-gondola": ["Make the seat on the right match the seat on the left: the same tall wing armchair in red "
                       "with gold brocade swirls and a cream cushion, mirrored, standing exactly where the right "
                       "seat stands now and at the same size."],
}  # the Tokyo Izakaya's taller chair backs were tried at seeds 13 and 14 and rejected (they cover its signs)
REVISE = ("Edit the attached image. Keep everything else exactly as it is: the same camera, framing, flat 2D style, "
          "outlines, colours, lettering, and the round table in the lower middle at the same place and size, with "
          "nobody in the scene. Every sign stays whole inside the frame and correctly spelled. Change only this: ")


def revise(work: Path, slug: str, seed: int, cap: float) -> Path:
    """Apply every revision of `slug` not yet applied (counted by `rejected/r<n>.png`), each an edit of the plate."""
    plate = work / "scenes" / slug / "bg_flat.png"
    rej = plate.parent / "rejected"
    for n, change in enumerate(REVISIONS.get(slug, []), 1):
        if (rej / f"r{n}.png").exists():
            continue
        from ..providers.fal import FalQueue, data_uri

        text = REVISE + change
        q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
        book(f"{slug}.r{n}.seed{seed}", cap)
        res = q.run(NB_MODEL, {"prompt": text, "image_urls": [data_uri(plate)], "num_images": 1, "resolution": "2K",
                               "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
        rej.mkdir(exist_ok=True)
        plate.rename(rej / f"r{n}.png")
        Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(plate)
        with (plate.parent / "bg_flat.txt").open("a") as f:
            f.write(f"\nrevision {n}, seed {seed}:\n{text}\n")
        staging_sheet(plate, plate.parent / "staging.jpg")
    return plate


# slug -> (change, box on the 1280x720 frame): a local fix of a plate (5:4:23h). Only the box is taken from the edit,
# feathered into the plate, so nothing outside it can change; the edit is refused when it changed the plate outside
# the box anyway (a redraw rather than a fix). The café's plate is `WORK/bg_flat.png`; the others' are under scenes/.
PLATE_FIXES: dict[str, tuple[str, tuple[int, int, int, int]]] = {
    "castle-library-cafe": (
        "Remove the small terracotta cup that stands on the dark round side table just to the right of the white "
        "candle, behind the big round table. Where the cup was, continue the brick wall behind and the dark side "
        "table's top and edge exactly as they look around it. Leave the candle, its flame, the books and everything "
        "else exactly as they are.", (649, 446, 712, 512)),
}
FIX_MAX_OUTSIDE = 6.0  # mean absolute difference (0-255, blurred, at 1280x720) allowed outside the box


def patch(old: Image.Image, new: Image.Image, box: tuple[int, int, int, int]) -> Image.Image:
    """`new` inside `box` (1280x720 frame px), feathered outward over 8 px into `old`, which is kept elsewhere."""
    from PIL import ImageFilter

    sx, sy = old.width / 1280, old.height / 720
    f = round(8 * sx)
    bx0, by0, bx1, by1 = box
    mask = Image.new("L", old.size, 0)
    ImageDraw.Draw(mask).rectangle([bx0 * sx, by0 * sy, bx1 * sx, by1 * sy], fill=255)
    mask = mask.filter(ImageFilter.MaxFilter(2 * (f // 2) + 1)).filter(ImageFilter.GaussianBlur(f / 2))
    return Image.composite(new, old, mask)


def plate_path(work: Path, slug: str) -> Path:
    from ..date.scenes import CAFE

    return work / "bg_flat.png" if slug == CAFE else work / "scenes" / slug / "bg_flat.png"


def fix_plate(work: Path, slug: str, seed: int, cap: float) -> Path:
    """Apply `PLATE_FIXES[slug]` once (the old plate kept as `scenes/<slug>/rejected/fix_plate.png`)."""
    import numpy as np
    from PIL import ImageFilter

    plate = plate_path(work, slug)
    rej = work / "scenes" / slug / "rejected"
    if (rej / "fix_plate.png").exists():
        return plate
    from ..providers.fal import FalQueue, data_uri

    change, (bx0, by0, bx1, by1) = PLATE_FIXES[slug]
    text = REVISE + change
    q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
    book(f"{slug}.fix.seed{seed}", cap)
    res = q.run(NB_MODEL, {"prompt": text, "image_urls": [data_uri(plate)], "num_images": 1, "resolution": "2K",
                           "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
    old = Image.open(plate).convert("RGB")
    new = Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").resize(old.size, Image.LANCZOS)
    rej.mkdir(parents=True, exist_ok=True)
    new.save(rej / f"fix_edit_seed{seed}.png")
    small = lambda im: np.asarray(im.resize((1280, 720), Image.LANCZOS).filter(ImageFilter.GaussianBlur(2))).astype(float)
    diff = np.abs(small(old) - small(new)).mean(2)
    out = np.ones_like(diff, bool)
    out[by0 - 8:by1 + 8, bx0 - 8:bx1 + 8] = False
    if diff[out].mean() > FIX_MAX_OUTSIDE:
        raise RuntimeError(f"{slug}: the edit changed the plate outside the fix's box (mean difference "
                           f"{diff[out].mean():.1f}); kept as {rej / f'fix_edit_seed{seed}.png'}, plate unchanged")
    plate.rename(rej / "fix_plate.png")
    patch(old, new, (bx0, by0, bx1, by1)).save(plate)
    with (rej.parent / "fix.txt").open("a") as f:
        f.write(f"seed {seed}, box {(bx0, by0, bx1, by1)}, mean difference outside {diff[out].mean():.2f}:\n{text}\n")
    return plate


def staging_sheet(plate: Path, out: Path) -> Path:
    """The plate with the renderer's table and the two figures' boxes drawn over it, for review."""
    im = Image.open(plate).convert("RGB").resize((1280, 720), Image.LANCZOS)
    d = ImageDraw.Draw(im)
    (cx, cy), (rx, ry) = TABLE["c"], TABLE["r"]
    d.ellipse([cx - rx, cy - ry, cx + rx, cy + ry], outline=(0, 255, 0), width=4)
    for box in FIGURES.values():
        d.rounded_rectangle(box, radius=40, outline=(255, 0, 255), width=4)
    im.save(out, quality=88)
    return out


def draw(work: Path, previews: Path, slug: str, ref: Path, seed: int, cap: float) -> Path:
    out = work / "scenes" / slug / "bg_flat.png"
    if out.exists():
        return out
    src = P.latest(previews, STAGING[slug][0])
    if not src.exists():
        raise FileNotFoundError(f"no preview plate {src}")
    from ..providers.fal import FalQueue, data_uri  # network client, imported only when a call is made

    text, refs = prompt(slug), [data_uri(ref)]  # the café's plate alone: an edit copies any second plate's camera
    q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
    book(f"{slug}.seed{seed}", cap)
    res = q.run(NB_MODEL, {"prompt": text, "image_urls": refs, "num_images": 1, "resolution": "2K",
                           "output_format": "png", "seed": seed, "aspect_ratio": "16:9"})
    out.parent.mkdir(parents=True, exist_ok=True)
    Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(out)
    (out.parent / "bg_flat.txt").write_text(f"seed {seed}, from {src.name}\n{text}\n")
    staging_sheet(out, out.parent / "staging.jpg")
    return out


def main(argv: list[str] | None = None) -> None:
    ap = argparse.ArgumentParser(prog="studio locations scenes")
    ap.add_argument("work", type=Path, help="the date renderer's art folder (5:4:20)")
    ap.add_argument("previews", type=Path, help="the location previews' work folder (5:4:22)")
    ap.add_argument("staging_ref", type=Path, help="the café's bg_flat.png")
    ap.add_argument("--only", default="")
    ap.add_argument("--seed", type=int, default=7)
    ap.add_argument("--cap", type=float, default=CAP_USD, help="USD the scene may reach in all (raised only by the human)")
    ap.add_argument("--fix", default="", help="apply PLATE_FIXES to this scene's plate and stop")
    a = ap.parse_args(argv)
    if a.fix:
        if a.fix not in PLATE_FIXES:
            raise SystemExit(f"no fix for {a.fix}")
        print(fix_plate(a.work, a.fix, a.seed, a.cap), flush=True)
        return
    slugs = [k for k in a.only.split(",") if k] or list(STAGING)
    if unknown := [k for k in slugs if k not in STAGING]:
        raise SystemExit(f"unknown scenes: {', '.join(unknown)}")
    if not a.staging_ref.is_file():
        raise SystemExit(f"staging reference not found: {a.staging_ref}")
    for s in slugs:
        try:
            draw(a.work, a.previews, s, a.staging_ref, a.seed, a.cap)
            print(revise(a.work, s, a.seed, a.cap), flush=True)
        except Exception as e:  # one failed scene must not stop the others
            print(f"{s}: FAILED {e}", flush=True)


if __name__ == "__main__":
    main()
