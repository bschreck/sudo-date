"""Implements 5:4:20b.

Take 2 faces: concept 7's own face art (both heads, cropped and enlarged 3x) with mouth, blink, gaze and brow variants
made by Ideogram v3 masked edits of that same art, so every variant keeps the concept's line weight and scale.

Run: python -m dma_studio.styletest.faces WORK_DIR [names...]
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image, ImageDraw

from .paid import ideogram_edit

CROP = (296, 36, 840, 276)  # concept px; both heads
K = 3  # enlargement of the crop
# regions in the enlarged crop: (ada box, bram box)
MOUTH = ((250, 500, 400, 590), (1215, 392, 1425, 472))
EYES = ((182, 372, 458, 458), (1180, 258, 1448, 334))
BROWS = ((182, 330, 458, 386), (1168, 202, 1452, 262))

STYLE = ("Flat 2D vector cartoon illustration of two adults in their early thirties, a woman with a chestnut bob and "
         "freckles on the left and a bearded man on the right, thick dark charcoal outlines of one even weight, flat "
         "colours, no gradients. ")
MOUTHS = {
    "A": "Both have their lips pressed gently together, closed mouths drawn as one short straight line, as when saying 'm'.",
    "B": "Both are talking with their mouths slightly open, a narrow dark opening showing a row of white upper teeth.",
    "C": "Both are talking with their mouths half open, a dark mouth opening with white upper teeth and a little pink tongue.",
    "D": "Both are talking with their mouths wide open, saying 'ah', a big dark rounded opening with white upper teeth and a pink tongue.",
    "E": "Both are saying 'oh' with rounded open mouths, a dark oval opening.",
    "F": "Both are saying 'oo' with small puckered rounded lips, a tiny dark round opening.",
    "G": "Both are saying 'f', the upper teeth resting on the lower lip, mouths nearly closed.",
    "H": "Both are saying 'l', mouths open with the tip of the pink tongue touching behind the upper teeth.",
}
VARIANTS = {
    **{f"mouth_{k}": (MOUTH, v) for k, v in MOUTHS.items()},
    "mouth_A2": (MOUTH, ("Both have their mouths closed, lips pressed together, each mouth drawn only as one short flat dark "
                        "line of the same outline weight, no lips drawn, no lipstick, no colour.")),
    "mouth_E2": (MOUTH, ("Both say 'oh': each mouth is a small open upright oval, filled dark brown-red with a little pink "
                        "tongue at the bottom, a thick dark outline, no lips drawn, the same flat style as the eyes.")),
    "mouth_F2": (MOUTH, ("Both say 'oo': each mouth is a small round dark opening, a little narrower than it is tall, "
                        "with a thick dark outline, no lips drawn, no rings, the same flat style as the eyes.")),
    "gaze": (EYES, ("The woman looks to her left toward the man, the man looks to his right toward the woman: their eyes "
                   "are open with the dark irises shifted sideways toward each other, same eye shapes, same lashes on her.")),
    "blink": (EYES, ("Both have their eyes gently closed in a blink, each closed eye drawn as a single short downward-curved "
                    "dark line with the same outline weight, lashes on her.")),
    "brows_up": (BROWS, "Both raise their eyebrows in pleased surprise, the same eyebrow shapes and colours lifted higher and arched."),
    "brows_soft": (BROWS, "Both tilt their eyebrows up at the inner ends in a warm, sympathetic expression, same eyebrow colours."),
}


def base(work: Path, concept: Path) -> Path:
    p = work / "faces_base.png"
    if not p.exists():
        im = Image.open(concept).convert("RGB").crop(CROP)
        im.resize((im.width * K, im.height * K), Image.LANCZOS).save(p)
    return p


def mask_for(size, boxes) -> Image.Image:
    m = Image.new("L", size, 255)
    d = ImageDraw.Draw(m)
    for b in boxes:
        d.rounded_rectangle(b, radius=18, fill=0)
    return m


def make(work: Path, concept: Path, names: list[str]) -> None:
    b = base(work, concept)
    size = Image.open(b).size
    for k, name in enumerate(names):
        boxes, words = VARIANTS[name]
        ideogram_edit(work, f"face_{name}", STYLE + words, b, mask_for(size, boxes), 700 + list(VARIANTS).index(name))


if __name__ == "__main__":
    w = Path(sys.argv[1])
    make(w, w / "in/concept/flat2d_s23.png", sys.argv[2:] or list(VARIANTS))
