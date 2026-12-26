"""Implements 13:3:2b, 13:3:2g.

The 18 default characters picked from the round-2 sheet (all of them, with one seed per set): each trio image is cut into its three figures, which are the design images the kit builder starts from.

Run: python -m dma_studio.cast.designs SRC_DIR OUT_DIR   (SRC_DIR holds r2_<set>_s<seed>.png or .jpg)
"""

from __future__ import annotations

import sys
from dataclasses import dataclass
from pathlib import Path

import numpy as np
from PIL import Image


@dataclass(frozen=True)
class Character:
    id: str
    name: str
    set: str
    presentation: str  # masculine | feminine | neutral
    blurb: str
    pale_fill: bool = False  # the body is a white or grey fill beside larger coloured parts (13:3:2c)
    fill_hue: float | None = None  # hue in degrees of the main body fill, where a larger fill of another colour (a
    # cream face) would otherwise be taken for it (13:3:2c)
    note: str = ""  # added to the kit's base prompt where the cut design alone would mislead (13:3:2b)


# set key -> (picked seed, the three figures left to right)
PICKS: dict[str, tuple[int, tuple[Character, Character, Character]]] = {
    "mochi_critters": (11, (
        Character("mochi-cat", "Biscuit", "Mochi critters", "masculine", "A round grey cat with a little goatee, a knitted tie and a coffee in hand.",
                  note="Facial hair (13:3:2g): remove the moustache entirely; instead give him a small neat pointed "
                       "goatee in dark charcoal on his chin just under the mouth, clearly visible, with no moustache "
                       "and nothing above the mouth"),
        Character("mochi-bunny", "Clementine", "Mochi critters", "feminine", "A peach bunny with long ears and a little red handbag."),
        Character("mochi-seal", "Pebble", "Mochi critters", "neutral", "A calm, round charcoal seal."),
    )),
    "plush_monsters": (11, (
        Character("plush-horns", "Bruno", "Plush monsters", "masculine", "A fuzzy blue monster with little horns and a bow tie."),
        Character("plush-ram", "Rosie", "Plush monsters", "feminine", "A fuzzy pink monster with curly ram horns and a flower."),
        Character("plush-fluff", "Sunny", "Plush monsters", "neutral", "A fuzzy marigold monster with a flower behind one ear."),
    )),
    "cafe_food": (23, (
        Character("cafe-mug", "Joe", "Café food folk", "masculine", "A coffee mug with a big moustache, a fedora and a tie.", pale_fill=True),
        Character("cafe-bonbon", "Bonbon", "Café food folk", "feminine", "A pink sweet with a bow and a pearl necklace."),
        Character("cafe-dumpling", "Bao", "Café food folk", "neutral", "A plump golden dumpling with a cheerful smile."),
    )),
    "pocket_bots": (23, (
        Character("bot-gent", "Bolt", "Pocket bots", "masculine", "A pale-blue robot with designer stubble, a bow tie and a briefcase.", pale_fill=True,
                  note="Facial hair (13:3:2g): remove the moustache entirely; instead give him stubble, a clearly visible "
                       "stipple of many small dark charcoal dots evenly covering his lower face around and below the "
                       "mouth and along the jaw like a five o'clock shadow, with no moustache shape and the mouth "
                       "left clear"),
        Character("bot-heart", "Dot", "Pocket bots", "feminine", "A white robot with a heart antenna.", pale_fill=True),
        Character("bot-pearl", "Pip", "Pocket bots", "neutral", "A coral robot with a string of pearls.", fill_hue=352),
    )),
    "cozy_spirits": (11, (
        Character("spirit-ghost", "Boris", "Cozy spirits", "masculine", "A dapper ghost with a full beard, a bowler hat and a tweed jacket.", pale_fill=True,
                  note="Facial hair (13:3:2g): replace the moustache with a full rounded beard in warm chestnut brown, "
                       "outlined in the outline colour, covering his cheeks, chin and upper lip and falling onto the top of "
                       "his chest, the small closed smile still showing through it; no separate black moustache"),
        Character("spirit-cloud", "Cirrus", "Cozy spirits", "feminine", "A fluffy pink cloud with a raindrop earring."),
        Character("spirit-ember", "Ember", "Cozy spirits", "neutral", "A warm flame spirit in a cap and a blue suit.",
                  note="This character is a living flame, not a human: draw the round peach head as a soft orange "
                       "flame-shaped body that rises into two or three rounded flickering flame tips above the cap, "
                       "keeping the small pink cap, the blue suit and the calm grown-up face"),
    )),
    "jelly_aliens": (23, (
        Character("jelly-zorb", "Zorb", "Jelly aliens", "masculine", "A blue jelly alien with a beard and a denim jacket."),
        Character("jelly-stella", "Stella", "Jelly aliens", "feminine", "A lilac jelly alien with star antennae and hoop earrings."),
        Character("jelly-glim", "Glim", "Jelly aliens", "neutral", "A calm mint jelly alien."),
    )),
}

CHARACTERS: tuple[Character, ...] = tuple(c for _, cs in PICKS.values() for c in cs)


def spans(img: Image.Image, min_w: int = 40) -> list[tuple[int, int]]:
    """Column spans of the figures: runs of columns holding more than a few non-background pixels."""
    a = np.asarray(img.convert("RGB")).astype(int)
    bg = np.median(a[:20].reshape(-1, 3), 0)
    cols = (np.abs(a - bg).sum(2) > 40).sum(0) > 3
    out, start = [], None
    for x, on in enumerate(list(cols) + [False]):
        if on and start is None:
            start = x
        elif not on and start is not None:
            if x - start >= min_w:
                out.append((start, x))
            start = None
    return out


def cut(src: Path, out: Path, pad: int = 24) -> dict[str, Path]:
    out.mkdir(parents=True, exist_ok=True)
    done = {}
    for key, (seed, chars) in PICKS.items():
        p = next((src / f"r2_{key}_s{seed}{ext}" for ext in (".png", ".jpg") if (src / f"r2_{key}_s{seed}{ext}").exists()))
        img = Image.open(p).convert("RGB")
        sp = spans(img)
        if len(sp) != 3:
            raise RuntimeError(f"{p.name}: expected 3 figures, found {len(sp)}")
        a = np.asarray(img).astype(int)
        bg = tuple(int(c) for c in np.median(a[:20].reshape(-1, 3), 0))
        for (x0, x1), ch in zip(sp, chars):
            rows = np.where((np.abs(a[:, x0:x1] - bg).sum(2) > 40).sum(1) > 2)[0]
            y0, y1 = int(rows.min()), int(rows.max()) + 1
            fig = img.crop((x0, y0, x1, y1))
            w, h = fig.size
            side = max(w, int(h * 0.75)) + 2 * pad  # 3:4 canvas, as the kit builder draws
            canvas = Image.new("RGB", (side, int(side * 4 / 3)), bg)
            canvas.paste(fig, ((side - w) // 2, (canvas.height - h) // 2))
            canvas = canvas.resize((768, 1024), Image.LANCZOS)
            dest = out / f"{ch.id}.png"
            canvas.save(dest)
            done[ch.id] = dest
    return done


if __name__ == "__main__":
    cut(Path(sys.argv[1]), Path(sys.argv[2]))
