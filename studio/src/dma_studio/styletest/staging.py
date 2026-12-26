"""Implements 5:4:20a, 5:4:20c, 5:4:20d.

Take 2 staging: seated three-quarter base art and drawn arm poses for Ada and Bram (fal Nano Banana Pro edits from the
concept 7 crops), and the café's `table_close` view redrawn as a flat illustration (a Nano Banana Pro edit of the plate,
concept 7 as the style reference).

Run: python -m dma_studio.styletest.staging WORK_DIR [names...]
"""

from __future__ import annotations

import sys
from pathlib import Path

from PIL import Image

from .paid import nano_banana

# the plate region the shot uses: the table's front edge at the bottom of the frame
BG_CROP = (240, 162, 1040, 612)

KEEP = ("Redraw exactly this character from the reference image, in exactly the same flat 2D vector cartoon style: the "
        "same thick dark charcoal outline of one even weight, flat colours with one soft shadow tone, no gradients, no "
        "texture, the same face, hair, proportions and outfit, the head the same size relative to the body as in the "
        "reference, clearly a grown-up adult in their early thirties, not childlike. ")
SEAT = ("Show {who} seated at a café table in a three-quarter view, body and face turned toward the {side} of the image, "
        "seen from the top of the head down to the table top. The torso goes down behind the table, and both forearms "
        "rest flat on the table top in front of {pos}, pointing toward the {side}, hands relaxed and empty, each hand with "
        "four fingers and a clear thumb. A plain cream ceramic mug, sized naturally for {pos} hand, stands on the table "
        "just beyond {pos} hands. The table top is one flat pure green (#00FF00) band with no outline and no shading "
        "across the bottom quarter of the image. Plain flat off-white background, nothing else, no shadow on the background.")
ADA = ("Ada, a woman of about thirty with a short wavy chestnut bob and freckles, in a mustard-ochre shearling coat with "
       "cream fleece collar and cuffs, a dusty-pink knit scarf and a grey knit sweater")
BRAM = ("Bram, a man of about thirty-two with short dark-brown swept hair and a trimmed beard, in a long rust-tan suede "
        "shearling coat with cream fleece collar and cuffs and a chunky grey knit turtleneck")
POSE = ("Keep this image exactly the same, every line, colour, the head, face, torso, the green table band and the "
        "background unchanged and in the same place, the same flat 2D cartoon style and outline weight. Change only "
        "the arms: {what} Hands have four fingers and a clear thumb, the mug stays the same size.")
POSES = {
    "ada_raise": ("ada", ("her arm nearer the viewer lifts off the table into an open-palmed explaining gesture at chest "
                         "height, palm up and toward the right; her other forearm stays resting on the table.")),
    "ada_hold": ("ada", "both hands wrap warmly around the mug, which stays on the table just in front of her."),
    "ada_sip": ("ada", ("her hand nearer the viewer lifts the mug by its handle to her lips and she sips from it, the "
                       "mug tilted, her eyes half closed; her other forearm stays resting on the table.")),  # 5:4:21d
    "bram_hold": ("bram", "both hands wrap around the mug, which stays on the table just in front of him."),
    "bram_sip": ("bram", ("his hand nearer the viewer lifts the mug by its handle to his lips and he sips from it, the "
                         "mug tilted, his eyes half closed; his other forearm stays resting on the table.")),
    "bram_raise": ("bram", ("his arm nearer the viewer lifts off the table into a relaxed open-handed gesture at chest "
                           "height, palm up and toward the left; his other forearm stays resting on the table.")),
}
# in-betweens: the first image is the resting drawing, the second the pose it moves to
MID = ("Keep the first image exactly the same, every line, colour, the head, face, torso, the green table band and the "
       "background unchanged and in the same place, the same flat 2D cartoon style and outline weight. Change only the "
       "arm nearer the viewer: draw it exactly half way through the move from where it rests in the first image to where "
       "it is in the second image: {what} Hands have four fingers and a clear thumb, the mug stays the same size.")
MIDS = {
    "ada_mid": ("ada", "ada_raise", ("the forearm lifted at a forty-five degree angle off the table, the hand turning palm "
                                    "up, still below chest height.")),
    "ada_mid_sip": ("ada", "ada_sip", ("her hand holding the mug by its handle, lifted half way between the table and "
                                      "her chin, the mug upright, her eyes open.")),  # 5:4:21d
    "bram_mid_sip": ("bram", "bram_sip", ("his hand holding the mug by its handle, lifted half way between the table and "
                                         "his chin, the mug upright, his eyes open.")),
    "bram_mid2": ("bram", "bram_raise", ("only the arm on the LEFT side of the image, the same arm that is raised in the "
                                        "second image, its forearm lifted at a forty-five degree angle off the table, "
                                        "the hand turning palm up, still below chest height; the arm on the right side "
                                        "of the image stays resting on the table exactly as in the first image.")),
    "bram_mid": ("bram", "bram_raise", ("the forearm lifted at a forty-five degree angle off the table, the hand turning "
                                       "palm up, still below chest height.")),
}
BG = ("Redraw the first image, a 3D render of a cosy castle library café, as a flat 2D vector illustration in exactly "
      "the style of the second image: the same thick dark charcoal outlines, flat colours with one soft shadow tone, no "
      "gradients, no texture, the same warm muted palette. Keep exactly the same composition, camera, perspective and "
      "framing, with every object in the same place and at the same size: the round table with its lit candle across "
      "the bottom, the window seat with its cushions, the tall windows with the snowy fir tree and falling snow, the "
      "stone pillars, the leather wing armchair, the small side table with books, the plants, the bookcase and the "
      "bentwood chairs. No people, no text. Simplify small details into clean grown-up shapes, like a modern indie 2D "
      "animated series.")


def make(work: Path, names: list[str]) -> dict[str, Path]:
    out = {}
    refs = {"ada": work / "in/concept/ref7_ada.png", "bram": work / "in/concept/ref7_bram.png"}
    if "seat_ada" in names:
        out["seat_ada"] = nano_banana(work, "seat_ada", KEEP + SEAT.format(who=ADA, side="right", pos="her"), [refs["ada"]],
                                      "3:4", 4101)
    if "seat_bram" in names:
        out["seat_bram"] = nano_banana(work, "seat_bram", KEEP + SEAT.format(who=BRAM, side="left", pos="him"),
                                       [refs["bram"]], "3:4", 4102)
    for k, (who, what) in POSES.items():
        if k in names:
            out[k] = nano_banana(work, k, POSE.format(what=what), [work / f"seat_{who}.png", refs[who]], "3:4",
                                 4200 + list(POSES).index(k))
    for k, (who, to, what) in MIDS.items():
        if k in names:
            src = work / (f"{who}_hold.png" if k.endswith("_mid_sip") else f"seat_{who}.png")
            out[k] = nano_banana(work, k, MID.format(what=what), [src, work / f"{to}.png"], "3:4",
                                 4400 + list(MIDS).index(k))
    if "bg" in names:
        src = work / "bg_src.png"
        im = Image.open(work / "in/plate/plate.png").convert("RGB").crop(BG_CROP)
        im.resize((im.width * 2, im.height * 2), Image.LANCZOS).save(src)
        out["bg"] = nano_banana(work, "bg_flat", BG, [src, work / "in/concept/flat2d_s23.png"], "16:9", 4301)
    return out


if __name__ == "__main__":
    print(make(Path(sys.argv[1]), sys.argv[2:]))
