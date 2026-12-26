"""Bram v1, part-based (fidelity sprint B applied to Bram): own neutral head, groomed hair, reused body.

Implements 5:4:7i, 5:4:15h (the approach of 5:4:7e, rendered through 5:4:7d). Steps, each content-addressed
in the cache and every paid call recorded in the ledger (locked append):

  face    fal Nano Banana Pro edit from Bram's isolated target crop: a bald head-and-neck FRONT view
          with a NEUTRAL closed mouth (smiles and visemes come later from face shape keys).
  side    the same head turned to a 90-degree profile (mirrored here when the editor turns it the
          wrong way, since it confuses left and right); the other profile is its mirror.
  head    fal Hunyuan 3D v3.6 multi-view (front + left + right), 4k PBR texture.
  grin    (B2) the bald front again, with the target's own warm toothy grin and a short boxed beard.
  head2   (B2) fal Hunyuan 3D v3.6 single view of the grin, 4k PBR texture.
  closed  (B3, 5:4:15b) the bald front again with a relaxed closed mouth (lips together, no teeth), from the target
          and the B2 grin front, for the animation head; `head3` its single-view Hunyuan head; `b3` dry-runs both.
  assemble  bpy (`sprint/blender_bram.py`): the candidate `characters.bram.candidates.<--name>` of the
          recipe (every setting a recipe value, 5:4:7d): pinned rigged Meshy body (slimmed from B2) cut
          inside the scarf + head + strand hair, brows, lashes and beard, shared kit, coat and vest finishes.

Run: `uv run python -m dma_studio.sprint.bram <step> [--variant N] [--name NAME] [--dry-run]`. The whole Bram v1
build is held to BUDGET_USD (ledger entries with `.bram_B.` in the element), every run to RUN_CAP_USD.
"""

from __future__ import annotations

import argparse
import io
import json
from pathlib import Path

from PIL import Image, ImageOps

from .. import cache, ledger
from ..providers import PlannedCall
from ..recipe import Recipe, load
from . import parts

SCENE = "castle_library_cafe"
CID = "bram"
TAG = "bram_B"
BUDGET_USD = 6.80  # Bram total: 2.30 spent on v1 (B1) plus 4.50 approved for B2
RUN_CAP_USD = 4.50
HEAD_MODEL = parts.HEAD_MODEL  # hunyuan-3d/v3.6/image-to-3d
HEAD_USD_MULTI = parts.HEAD_USD_MULTI
EDIT_USD = parts.EDIT_USD
# Head-and-shoulders square of the 576x1536 isolated crop (his head touches the top edge).
FACE_BOX = (40, 0, 360, 320)

FACE_EDIT = (
    "Using the man in the first image (a stylized 3D animated feature film character; the second image shows his "
    "whole figure) as the exact identity reference, render a character head study of the same man: FRONT VIEW, head "
    "and neck only, looking straight into the camera, head perfectly level and centred, filling most of the square "
    "frame with a little grey space above the head. He is completely bald: a smooth, hairless, skin-coloured scalp "
    "with a natural adult male skull shape, both ears fully visible, no hair on the head at all, no hat. Keep his "
    "exact face: the same warm brown eyes, the same thick dark eyebrows, the same straight nose, the same short dark "
    "beard stubble on the jaw, chin, cheeks and upper lip, the same warm tan skin tone; an attractive man of about 32. "
    "NEUTRAL relaxed expression: mouth closed with the lips gently together, no smile, no teeth visible, relaxed "
    "cheeks, symmetric mouth. The bare neck is visible down to the collarbones, nothing below: no clothing, no scarf. "
    "Plain flat mid-grey studio background, soft even frontal lighting without strong shadows. No text."
)
SIDE_EDIT = (
    "Show the same bald character head from the first image as an exact 90-degree SIDE PROFILE VIEW: the head faces "
    "the LEFT edge of the image, the nose points left, we see one ear and one eye. Same "
    "face, same neutral closed mouth with lips together, same short dark beard stubble on jaw, chin and upper lip, same "
    "dark eyebrows, same completely bald smooth scalp with no hair, same neck down to the collarbones, same scale and "
    "head size, same lighting and plain flat grey background, head level. Stylized 3D animated feature film look. "
    "No text."
)


def _recipe() -> Recipe:
    return load(SCENE)


def target(recipe: Recipe) -> tuple[Path, str]:
    """Bram's 2D target: the pinned isolated crop (else the reference crop of the chosen look)."""
    k = cache.read_lock(recipe.scene_id).get(f"characters.{CID}", {}).get("concept.isolated")
    if not k or not cache.has("concept", k):
        raise RuntimeError("characters.bram: no isolated target crop pinned")
    return cache.stage_dir("concept", k) / "image.png", k


def face_ref(recipe: Recipe) -> tuple[Path, str]:
    img, k = target(recipe)
    im = Image.open(img).convert("RGB").crop(FACE_BOX).resize((960, 960), Image.LANCZOS)
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), k


# Palette sample regions of the 576x1536 isolated target crop (x0, y0, x1, y1): raw pixel medians, the
# same convention as Ada's TARGET_PALETTE (every colour read from the target, none from adjectives).
PALETTE_BOXES = {
    "coat": (330, 850, 460, 1150),  # the coat's front panel (mid-tone, not the lit sleeve: that read salmon)
    "shearling": (330, 330, 380, 420),  # lapel
    "scarf": (190, 320, 250, 370),
    "trousers": (150, 950, 230, 1150),
    "boots": (300, 1350, 370, 1480),
    "hair": (120, 0, 250, 30),
    "vest": (125, 420, 148, 690),  # the vest's left front (warm brown knit), below the scarf, inside the coat
    "skin": (167, 47, 210, 58),  # forehead, between the brows and the hairline (his warm tan)
}
# The same parts on a candidate's look-dev portrait (1024 x 1280, 5:4:7d stage), for calibrating a colour
# against how the look-dev stage renders it: target pixels over the reference candidate's rendered pixels.
RENDER_BOXES = {"skin": (440, 200, 520, 224), "shearling": (200, 860, 260, 1000), "scarf": (400, 640, 520, 700)}
# Garment colour boxes on the target for a recolour (B2c): only the part itself, lit and shaded, no coat, skin or beard
# (the shearling's right lapel and right cuff; the scarf's lower roll, under the beard).
GARMENT_BOXES = {"shearling": ((275, 300, 320, 420), (420, 690, 540, 770)), "scarf": ((120, 260, 280, 330),)}


def garment_colours(recipe: Recipe) -> dict:
    """{part: sRGB 0-1}: the median of the target's pixels over a garment's boxes (its hue and saturation)."""
    import numpy as np

    img, _ = target(recipe)
    t = np.asarray(Image.open(img).convert("RGB")).astype(float) / 255
    return {k: tuple(float(x) for x in np.median(np.concatenate([t[y0:y1, x0:x1].reshape(-1, 3) for x0, y0, x1, y1 in bs]), 0))
            for k, bs in GARMENT_BOXES.items()}


def lookdev_gain(recipe: Recipe, ref: str) -> dict:
    """{part: sRGB gain}: the target's median over the reference candidate's look-dev portrait median."""
    import numpy as np

    from ..fidelity import lookdev_dir

    img, _ = target(recipe)
    t = np.asarray(Image.open(img).convert("RGB")).astype(float)
    r = np.asarray(Image.open(lookdev_dir(recipe, CID) / ref / "portrait.png").convert("RGB")).astype(float)
    out = {}
    for k, (x0, y0, x1, y1) in RENDER_BOXES.items():
        tx0, ty0, tx1, ty1 = PALETTE_BOXES[k]
        tm = np.median(t[ty0:ty1, tx0:tx1].reshape(-1, 3), 0)
        rm = np.median(r[y0:y1, x0:x1].reshape(-1, 3), 0)
        out[k] = tuple(float(x) for x in np.clip(tm / np.maximum(rm, 1.0), 0.2, 2.0))
    return out
IRIS_CENTRES = ((146.7, 97.7), (213.0, 89.0))  # pupil centres in the crop


def _hex(c) -> str:
    return "#%02x%02x%02x" % tuple(int(round(x)) for x in c)


def palette(recipe: Recipe) -> dict:
    """Target colours sampled from the isolated crop's pixels, plus the iris colour: the mid-luminance,
    saturated pixels within 5 px of each pupil (neither pupil, catch-light nor sclera)."""
    import colorsys

    import numpy as np

    img, _ = target(recipe)
    a = np.asarray(Image.open(img).convert("RGB")).astype(float)
    out = {k: _hex(np.median(a[y0:y1, x0:x1].reshape(-1, 3), 0)) for k, (x0, y0, x1, y1) in PALETTE_BOXES.items()}
    yy, xx = np.mgrid[0:a.shape[0], 0:a.shape[1]]
    ring = np.zeros(a.shape[:2], bool)
    for cx, cy in IRIS_CENTRES:
        ring |= (xx - cx) ** 2 + (yy - cy) ** 2 < 5.0**2
    px = a[ring]
    hsv = np.array([colorsys.rgb_to_hsv(*(p / 255)) for p in px])
    sel = px[(hsv[:, 2] > 0.12) & (hsv[:, 2] < 0.55) & (hsv[:, 1] > 0.3)]
    out["iris"] = _hex(np.median(sel if len(sel) else px, 0))
    return out


def plan_face(recipe: Recipe, variant: int) -> PlannedCall:
    face, k = face_ref(recipe)
    full, _ = target(recipe)
    return parts._fal_edit_call(f"characters.{CID}.{TAG}.face_v{variant}", FACE_EDIT, [face, full],
                                [k, f"box{FACE_BOX}"], 7200 + variant)


def plan_side(recipe: Recipe, variant: int) -> PlannedCall:
    f = plan_face(recipe, variant)
    if not cache.has("concept", f.cache_key):
        raise RuntimeError("run `face` first")
    return parts._fal_edit_call(f"characters.{CID}.{TAG}.side_v{variant}", SIDE_EDIT,
                                [cache.stage_dir("concept", f.cache_key) / "image.png"], [f.cache_key], 7300 + variant)


def facing(img: Path) -> str:
    """Which image edge a profile faces: the nose side holds more foreground below the eyes than the nape side."""
    import numpy as np

    a = np.asarray(Image.open(img).convert("RGB")).astype(float)
    bg = np.median(np.concatenate([a[:30, :30].reshape(-1, 3), a[:30, -30:].reshape(-1, 3)]), 0)
    fg = np.abs(a - bg).sum(2) > 40
    n = a.shape[0]
    band = fg[int(n * 0.35):int(n * 0.6)]
    cols = np.nonzero(band.any(0))[0]
    if not len(cols):
        return "left"
    mid = (cols.min() + cols.max()) / 2
    # the face (nose, lips) sticks out of the skull ellipse: the side with the extreme pixel further from
    # the skull's own centre (top band) is the face side
    top = fg[int(n * 0.12):int(n * 0.25)]
    tc = np.nonzero(top.any(0))[0]
    centre = (tc.min() + tc.max()) / 2 if len(tc) else mid
    return "left" if (centre - cols.min()) > (cols.max() - centre) else "right"


def plan_head(recipe: Recipe, variant: int) -> PlannedCall:
    f, s = plan_face(recipe, variant), plan_side(recipe, variant)
    tree = {"front": f"face_v{variant}", "left": f"side_v{variant}(faces-left)", "right": "mirror-of-left",
            "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key, s.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.{TAG}.head_v{variant}", HEAD_USD_MULTI, key,
                       (f.cache_key, s.cache_key, tree))


def head_glb(recipe: Recipe, variant: int) -> Path:
    return cache.stage_dir("mesh", plan_head(recipe, variant).cache_key) / "model.glb"


def head2_glb(recipe: Recipe, variant: int) -> Path:
    return cache.stage_dir("mesh", plan_head2(recipe, variant).cache_key) / "model.glb"


def spent() -> float:
    if not ledger.LEDGER.exists():
        return 0.0
    rows = [json.loads(l) for l in ledger.LEDGER.read_text().splitlines() if l.strip()]
    return round(sum(r["est_usd"] for r in rows if f".{TAG}." in r["element"]), 4)


def gate(todo: list[PlannedCall], dry_run: bool, cap: float | None = None) -> bool:
    """Per-run cap, the Bram budget and the scene ceiling; prints the estimate before anything is paid."""
    total = ledger.check_cap(todo, RUN_CAP_USD if cap is None else cap, False)
    r = load(SCENE)
    ledger.check_scene(SCENE, total, r.budget.scene_usd)
    s = spent()
    print(f"  estimate {total:.2f} USD this run; Bram spent {s:.2f} of {BUDGET_USD:.2f} USD")
    if s + total > BUDGET_USD + 1e-9:
        raise ledger.OverCap(f"Bram budget: {s:.2f} + {total:.2f} > {BUDGET_USD:.2f} USD")
    return not dry_run and bool(todo)


def run_edit(recipe: Recipe, c: PlannedCall, dry_run: bool, cap: float | None = None) -> Path | None:
    todo = [] if cache.has("concept", c.cache_key) else [c]
    print(f"{c.element}: {'cached' if not todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if gate(todo, dry_run, cap):
        parts._run_edit(recipe, c, False, False)  # ledgered inside, as soon as fal returns
    return cache.stage_dir("concept", c.cache_key) / "image.png" if cache.has("concept", c.cache_key) else None


def profile_left(img: Path) -> Path:
    """The profile as a left view (nose toward the image's left edge), mirrored if the editor turned it right."""
    im = Image.open(img).convert("RGB")
    if facing(img) == "right":
        im = ImageOps.mirror(im)
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png")


def run_head(recipe: Recipe, variant: int, dry_run: bool) -> Path | None:
    from ..providers.fal import FalQueue
    from .oneshot import fal_upload

    c = plan_head(recipe, variant)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    print(f"{c.element}: {c.model} {'cached' if not todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if gate(todo, dry_run):
        fk, sk_, tree = c.request
        front = parts._grey_square(cache.stage_dir("concept", fk) / "image.png")
        left = parts._grey_square(profile_left(cache.stage_dir("concept", sk_) / "image.png"))
        buf = io.BytesIO()
        ImageOps.mirror(Image.open(left).convert("RGB")).save(buf, "PNG")
        right = cache.put_blob(buf.getvalue(), ".png")
        # images go up to the fal CDN (a 2K data URI request failed downstream)
        out = parts._fal_run(c, {"image_url": fal_upload(front),
                                 "view_images": [{"view": "left", "image_url": fal_upload(left)},
                                                 {"view": "right", "image_url": fal_upload(right)}],
                                 "generate_type": "Normal", "face_count": tree["faces"], "enable_pbr": tree["pbr"],
                                 "texture_resolution": tree["texture"], "texture_format": "png"}, recipe)
        d = cache.prepare("mesh", c.cache_key)
        (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
        for n, p in (("front", front), ("left", left), ("right", right)):
            (d / f"{n}.png").write_bytes(p.read_bytes())
        (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
        cache.commit("mesh", c.cache_key)
        print("  generated head")
    return head_glb(recipe, variant) if cache.has("mesh", c.cache_key) else None


# ------------------------------------------------------------------ B2: a new head from the target's own grinning face
GRIN_EDIT = (
    "Image 1 shows an adult man about 32 years old, a stylized 3D animated feature film character. Create a character "
    "head study of this SAME adult man, keeping his exact adult face from image 1: his warm, open, broad toothy grin "
    "with the teeth showing, the cheeks raised by the smile with smile lines, smiling eyes slightly narrowed by the "
    "smile, his warm brown eyes looking straight into the camera, his natural tapered dark eyebrows, his nose, his "
    "olive-tan skin, and his short full dark-brown boxed beard and moustache. Show him completely bald with a smooth "
    "round hairless scalp and both ears visible (no hair on the head, no hat), head perfectly level, symmetric FRONT "
    "view, bare neck down to the collarbones, no clothing. Match the framing, head size and plain mid-grey studio "
    "background of image 2, soft even lighting. He is an adult man about 32: not a child, not a teenager, no baby "
    "face, no oversized eyes."
)


def target_face_crop(recipe: Recipe) -> tuple[Path, str]:
    """The target's head and shoulders, upscaled 3x (the image model reads the face better large)."""
    img, k = target(recipe)
    im = Image.open(img).convert("RGB").crop(FACE_BOX).resize((960, 960), Image.LANCZOS)
    buf = io.BytesIO()
    im.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), k


def plan_grin(recipe: Recipe, variant: int = 1) -> PlannedCall:
    tgt, k = target_face_crop(recipe)
    frame = plan_face(recipe, 1)  # framing/background reference: the B1 bald front
    if not cache.has("concept", frame.cache_key):
        raise RuntimeError("the B1 bald front (face_v1) is missing")
    return parts._fal_edit_call(f"characters.{CID}.{TAG}.grin_v{variant}", GRIN_EDIT,
                                [tgt, cache.stage_dir("concept", frame.cache_key) / "image.png"],
                                [k, frame.cache_key, f"box{FACE_BOX}x3"], 7400 + variant)


def plan_head2(recipe: Recipe, variant: int = 1) -> PlannedCall:
    f = plan_grin(recipe, variant)
    tree = {"front": f"grin_v{variant}", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.{TAG}.head2_v{variant}", parts.HEAD_USD_SINGLE, key, (f.cache_key, tree))


def run_head2(recipe: Recipe, variant: int, dry_run: bool) -> Path | None:
    from ..providers.fal import FalQueue
    from .oneshot import fal_upload

    c = plan_head2(recipe, variant)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    print(f"{c.element}: {c.model} single view {'cached' if not todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if gate(todo, dry_run):
        fk, tree = c.request
        if not cache.has("concept", fk):
            raise RuntimeError("run `grin` first")
        front = parts._grey_square(cache.stage_dir("concept", fk) / "image.png")
        out = parts._fal_run(c, {"image_url": fal_upload(front), "generate_type": "Normal", "face_count": tree["faces"],
                                 "enable_pbr": tree["pbr"], "texture_resolution": tree["texture"], "texture_format": "png"}, recipe)
        d = cache.prepare("mesh", c.cache_key)
        (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
        (d / "front.png").write_bytes(front.read_bytes())
        (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
        cache.commit("mesh", c.cache_key)
    return cache.stage_dir("mesh", c.cache_key) / "model.glb" if cache.has("mesh", c.cache_key) else None


CLOSED_EDIT = (
    "Image 1 shows an adult man about 32 years old, a stylized 3D animated feature film character; image 2 is a "
    "character head study of the same man, bald, grinning. Create the same head study of this SAME adult man with a "
    "RELAXED CLOSED MOUTH: his lips gently together and relaxed, full natural upper and lower lips clearly visible, "
    "no teeth showing, no grin, the mouth corners level or just softly turned up, a gentle, calm resting expression "
    "with relaxed cheeks and relaxed eyes. Keep everything else exactly as in image 2: his face shape, his warm brown "
    "eyes looking straight into the camera, his natural tapered dark eyebrows, his nose, his olive-tan skin, his "
    "short full dark-brown boxed beard and moustache (the beard stops at the lip line, the lips themselves bare), "
    "completely bald with a smooth round hairless scalp and both ears visible (no hair on the head, no hat), head "
    "perfectly level, symmetric FRONT view, bare neck down to the collarbones, no clothing, and the same framing, "
    "head size, plain mid-grey studio background and soft even lighting as image 2. He is an adult man about 32: "
    "not a child, not a teenager, no baby face, no oversized eyes."
)
CLOSED_RUN_CAP_USD = 2.00  # Bram's closed-mouth animation head (5:4:15b): one edit plus one single-view head


def plan_closed(recipe: Recipe, variant: int = 1) -> PlannedCall:
    """The bald front with a relaxed closed mouth (5:4:15b), from the target and B2's grin front (bram_B2d's head)."""
    tgt, k = target_face_crop(recipe)
    g = plan_grin(recipe, 1)
    if not cache.has("concept", g.cache_key):
        raise RuntimeError("the B2 grin front (grin_v1) is missing")
    return parts._fal_edit_call(f"characters.{CID}.{TAG}.closed_v{variant}", CLOSED_EDIT,
                                [tgt, cache.stage_dir("concept", g.cache_key) / "image.png"],
                                [k, g.cache_key, f"box{FACE_BOX}x3"], 7500 + variant)


def plan_head3(recipe: Recipe, variant: int = 1) -> PlannedCall:
    f = plan_closed(recipe, variant)
    tree = {"front": f"closed_v{variant}", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.{TAG}.head3_v{variant}", parts.HEAD_USD_SINGLE, key, (f.cache_key, tree))


def head3_glb(recipe: Recipe, variant: int) -> Path:
    return cache.stage_dir("mesh", plan_head3(recipe, variant).cache_key) / "model.glb"


def plan_b3(recipe: Recipe, variant: int = 1) -> list[PlannedCall]:
    """Every paid call of the closed-mouth head not yet in the cache (for the dry-run estimate)."""
    f = plan_closed(recipe, variant)
    h = plan_head3(recipe, variant)
    return [c for c, st in ((f, "concept"), (h, "mesh")) if not cache.has(st, c.cache_key)]


def run_single_head(recipe: Recipe, c: PlannedCall, dry_run: bool, cap: float | None = None) -> Path | None:
    """A single-view Hunyuan head from a cached front (its concept key in `c.request`)."""
    from ..providers.fal import FalQueue
    from .oneshot import fal_upload

    todo = [] if cache.has("mesh", c.cache_key) else [c]
    print(f"{c.element}: {c.model} single view {'cached' if not todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if gate(todo, dry_run, cap):
        fk, tree = c.request
        if not cache.has("concept", fk):
            raise RuntimeError("run the front step first")
        front = parts._grey_square(cache.stage_dir("concept", fk) / "image.png")
        out = parts._fal_run(c, {"image_url": fal_upload(front), "generate_type": "Normal", "face_count": tree["faces"],
                                 "enable_pbr": tree["pbr"], "texture_resolution": tree["texture"], "texture_format": "png"}, recipe)
        d = cache.prepare("mesh", c.cache_key)
        (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
        (d / "front.png").write_bytes(front.read_bytes())
        (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
        cache.commit("mesh", c.cache_key)
    return cache.stage_dir("mesh", c.cache_key) / "model.glb" if cache.has("mesh", c.cache_key) else None


def plan_b2(recipe: Recipe, variant: int = 1) -> list[PlannedCall]:
    """Every paid call of the B2 head (for the dry-run estimate)."""
    g = plan_grin(recipe, variant)
    tree = {"front": f"grin_v{variant}", "texture": "4k", "pbr": True, "faces": 300000}
    h = PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.{TAG}.head2_v{variant}", parts.HEAD_USD_SINGLE,
                    cache.stage_key("mesh", tree, [g.cache_key], "fal", HEAD_MODEL, None), None)
    return [c for c, st in ((g, "concept"), (h, "mesh")) if not cache.has(st, c.cache_key)]


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser("bram", description="Bram v1, part-based (Bible 5:4:7i)")
    p.add_argument("step", choices=["face", "side", "head", "grin", "head2", "b2", "closed", "head3", "b3", "assemble", "palette", "spent"])
    p.add_argument("--variant", type=int, default=1)
    p.add_argument("--name", default="bram_B2", help="candidate name: characters.bram.candidates.<name> in the recipe")
    p.add_argument("--dry-run", action="store_true")
    a = p.parse_args(argv)
    r = _recipe()
    if a.step == "face":
        print(run_edit(r, plan_face(r, a.variant), a.dry_run))
    elif a.step == "side":
        print(run_edit(r, plan_side(r, a.variant), a.dry_run))
    elif a.step == "head":
        print(run_head(r, a.variant, a.dry_run))
    elif a.step == "assemble":
        from . import blender_bram

        print(blender_bram.assemble(r, a.name))
    elif a.step == "grin":
        print(run_edit(r, plan_grin(r, a.variant), a.dry_run))
    elif a.step == "head2":
        print(run_head2(r, a.variant, a.dry_run))
    elif a.step == "b2":  # dry-run estimate of the whole B2 head
        todo = plan_b2(r, a.variant)
        for c in todo:
            print(f"  {c.element:<40} {c.est_usd:.2f} USD")
        gate(todo, True)
    elif a.step == "closed":  # the closed-mouth bald front (5:4:15b)
        print(run_edit(r, plan_closed(r, a.variant), a.dry_run, CLOSED_RUN_CAP_USD))
    elif a.step == "head3":
        print(run_single_head(r, plan_head3(r, a.variant), a.dry_run, CLOSED_RUN_CAP_USD))
    elif a.step == "b3":  # dry-run estimate of the whole closed-mouth head
        todo = plan_b3(r, a.variant)
        for c in todo:
            print(f"  {c.element:<40} {c.est_usd:.2f} USD")
        gate(todo, True, CLOSED_RUN_CAP_USD)
    elif a.step == "palette":
        print(palette(r))
    else:
        print(f"{spent():.2f} USD")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
