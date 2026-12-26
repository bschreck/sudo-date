"""Part-based character candidate (fidelity sprint B): own head, own hair, reused body.

Implements 5:4:7e (and renders through 5:4:7d); `assemble --name N` builds the recipe variant
`characters.ada.candidates.N` (5:4:7d). Steps, each content-addressed in the cache
and every paid call recorded in the ledger:

  views   Ideogram v3, character-referenced to the isolated target crop: hairless
          head-and-neck views (front variants, left profile) on plain grey.
  head    fal Hunyuan 3D v3.6 multi-view (front + left profile + its mirror as right),
          4k texture: a head that gets the whole texture budget.
  hairmesh (option b) Hunyuan 3D v3.6 geometry-only of a hair-only view.
  assemble  bpy: baseline body cut above the scarf + head + hair -> one .blend.

Run: `uv run python -m dma_studio.sprint.parts <step> [--dry-run] [--approve]`.
"""

from __future__ import annotations

import argparse
import io
import json
from pathlib import Path

from PIL import Image

from .. import cache, ledger
from ..providers import ImageRequest, PlannedCall, config, image_provider
from ..recipe import Recipe

SCENE = "castle_library_cafe"
CID = "ada"
HEAD_MODEL = "hunyuan-3d/v3.6/image-to-3d"
HEAD_USD_MULTI = 2.00  # textured, multi-view (fal model page, checked 2026-12-05)
HEAD_USD_SINGLE = 1.40
GEOM_USD_SINGLE = 0.60  # geometry only, single view
CAP_USD = 3.00  # per run, this sprint

HEAD_FRONT = (
    "Character head study of the same woman as the reference character: FRONT VIEW, head and neck only, "
    "looking straight into the camera, head perfectly level and centred, filling most of the square frame. "
    "She is completely bald: a smooth, round, hairless skin-coloured scalp with a natural skull shape, no hair at all, "
    "no hat, no cap; her natural eyebrows and eyelashes stay. Keep her exact face from the reference: {face}. "
    "Eyes open, looking at the viewer, a gentle pleasant closed-mouth smile. The bare neck is visible down to the "
    "collarbones, nothing below. No clothing, no scarf, no jewellery, no accessories. Plain flat mid-grey studio "
    "background, soft even frontal lighting without strong shadows. No text."
)
HEAD_SIDE = (
    "Character head study of the same woman as the reference character: exact SIDE PROFILE VIEW at 90 degrees, "
    "she faces the LEFT edge of the image, head level, head and neck only, centred, filling most of the square frame. "
    "She is completely bald: a smooth, round, hairless skin-coloured scalp with a natural skull shape, no hair at all, "
    "no hat, no cap; her natural eyebrows and eyelashes stay. Keep her exact face from the reference: {face}. "
    "Eyes open, a gentle pleasant closed-mouth smile. The bare neck is visible down to the collarbones, nothing below. "
    "No clothing, no scarf, no jewellery, no accessories. Plain flat mid-grey studio background, soft even lighting "
    "without strong shadows. No text."
)
HAIR_ONLY = (
    "A wig on its own, floating, no person, no head, no face, no mannequin: {hair}, the exact hairstyle of the "
    "reference character, seen from the front, the inside of the wig is hollow and dark. Rich glossy chestnut-brown "
    "hair with clear strand flow and wave clumps. Plain flat mid-grey background, soft even lighting. No text."
)


def _recipe() -> Recipe:
    from ..recipe import load

    return load(SCENE)


def target_key(recipe: Recipe) -> str:
    k = cache.read_lock(recipe.scene_id).get(f"characters.{CID}", {}).get("concept.isolated")
    if not k or not cache.has("concept", k):
        raise RuntimeError("isolated target crop is not generated")
    return k


def _target_ref(recipe: Recipe) -> tuple[Path, str]:
    """The isolated crop, cropped to head and shoulders so the reference is about the face."""
    k = target_key(recipe)
    im = Image.open(cache.stage_dir("concept", k) / "image.png").convert("RGB")
    head = im.crop((0, 0, im.width, int(im.width * 1.1)))
    buf = io.BytesIO()
    head.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), k


def plan_views(recipe: Recipe) -> list[PlannedCall]:
    prov = image_provider()
    ch = recipe.characters[CID]
    ref, k = _target_ref(recipe)
    face = ch.description
    neg = ", ".join([*recipe.style.negative, "hair", "hat", "cap", "headscarf", "wig", "clothing", "scarf", "child", "multiple people", "turned head", "tilted head"])
    specs = [("head_front1", HEAD_FRONT, 1), ("head_front2", HEAD_FRONT, 2), ("head_left", HEAD_SIDE, 3)]
    calls = []
    for name, tmpl, s in specs:
        req = ImageRequest(
            element=f"characters.{CID}.B_parts.{name}",
            prompt=f"{recipe.style.shape_language}. {tmpl.format(face=face)}",
            negative_prompt=neg,
            seed=ch.seed * 1000 + 700 + s,
            aspect="1x1",
            character_refs=(ref,),
        )
        tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect, "ref": "isolated-head-crop-1.1"}
        key = cache.stage_key("concept", tree, [k], prov.name, prov.model, req.seed)
        calls.append(PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req))
    return calls


# Front head crop (fraction of the 1024 view) and the protected face region of the bald edit.
HEAD_CROP = (212, 130, 812, 730)
FACE_ELLIPSE = (0.5, 0.496, 0.237, 0.272)  # cx, cy, rx, ry in the 1024 crop
NECK = (0.41, 0.59, 0.72)  # x0, x1, y0
BALD_PROMPT = (
    "The same woman, completely bald: a smooth, round, hairless skin-coloured scalp with a natural skull shape and "
    "both ears visible, no hair at all, no hat. Her face unchanged. Plain flat light grey studio background around the "
    "head and neck. Soft even lighting, stylized 3D animated feature film look."
)


def head_crop(recipe: Recipe, front: int) -> Path:
    views = {c.element.rsplit(".", 1)[1]: c.cache_key for c in plan_views(recipe)}
    im = Image.open(cache.stage_dir("concept", views[f"head_front{front}"]) / "image.png").convert("RGB")
    c = im.crop(HEAD_CROP).resize((1024, 1024), Image.LANCZOS)
    buf = io.BytesIO()
    c.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png")


def hair_mask(img: Path) -> bytes:
    """Black = hair to repaint: coloured (non-grey) pixels outside the face and neck, dilated."""
    import numpy as np
    from PIL import ImageFilter

    a = np.asarray(Image.open(img).convert("RGB")).astype(float) / 255
    n = a.shape[0]
    mx, mn = a.max(2), a.min(2)
    fg = (mx - mn) / (mx + 1e-6) > 0.12
    yy, xx = np.mgrid[0:n, 0:n] / n
    cx, cy, rx, ry = FACE_ELLIPSE
    face = ((xx - cx) / rx) ** 2 + ((yy - cy) / ry) ** 2 < 1
    neck = (xx > NECK[0]) & (xx < NECK[1]) & (yy > NECK[2])
    m = fg & ~face & ~neck & (yy < 0.87)
    m = np.asarray(Image.fromarray((m * 255).astype("uint8")).filter(ImageFilter.MaxFilter(25))) > 0
    m &= ~(((xx - cx) / (rx - 0.01)) ** 2 + ((yy - cy) / (ry - 0.01)) ** 2 < 1) & ~neck
    dark = (yy > 0.62) & (mx < 0.42) & (abs(xx - 0.5) > 0.15) & ~neck & (yy < 0.87)
    m |= np.asarray(Image.fromarray(dark.astype("uint8") * 255).filter(ImageFilter.MaxFilter(9))) > 0
    buf = io.BytesIO()
    Image.fromarray(np.where(m, 0, 255).astype("uint8")).save(buf, "PNG")
    return buf.getvalue()


def plan_bald(recipe: Recipe, front: int = 2) -> list[PlannedCall]:
    import hashlib

    prov = image_provider()
    base = head_crop(recipe, front)
    mask = hair_mask(base)
    views = {c.element.rsplit(".", 1)[1]: c.cache_key for c in plan_views(recipe)}
    req = ImageRequest(
        element=f"characters.{CID}.B_parts.head_bald{front}",
        prompt=BALD_PROMPT,
        negative_prompt="",
        seed=recipe.characters[CID].seed * 1000 + 720 + front,
        method="edit",
        base_image=base,
        mask_png=mask,
    )
    tree = {"prompt": req.prompt, "crop": HEAD_CROP, "mask": hashlib.sha256(mask).hexdigest()}
    key = cache.stage_key("concept", tree, [views[f"head_front{front}"]], prov.name, prov.model, req.seed)
    return [PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req)]


def leftover_hair_mask(img: Path) -> bytes:
    """Second bald pass: dark pixels (hair left beside the ears) outside the face and neck, dilated."""
    import numpy as np
    from PIL import ImageFilter

    a = np.asarray(Image.open(img).convert("RGB")).astype(float) / 255
    n = a.shape[0]
    mx = a.max(2)
    yy, xx = np.mgrid[0:n, 0:n] / n
    face = ((xx - 0.515) / 0.235) ** 2 + ((yy - 0.53) / 0.25) ** 2 < 1
    neck = (xx > 0.42) & (xx < 0.6) & (yy > 0.7)
    hair = (mx < 0.6) & ~face & ~neck & (yy < 0.88) & (yy > 0.1)
    hm = Image.fromarray(hair.astype("uint8") * 255).filter(ImageFilter.MinFilter(3)).filter(ImageFilter.MaxFilter(31))
    m = (np.asarray(hm) > 0) & ~(((xx - 0.515) / 0.225) ** 2 + ((yy - 0.53) / 0.24) ** 2 < 1) & ~neck
    buf = io.BytesIO()
    Image.fromarray(np.where(m, 0, 255).astype("uint8")).save(buf, "PNG")
    return buf.getvalue()


def plan_bald2(recipe: Recipe, front: int = 2) -> list[PlannedCall]:
    import hashlib

    prov = image_provider()
    k1 = plan_bald(recipe, front)[0].cache_key
    if not cache.has("concept", k1):
        raise RuntimeError("run the `bald` step first")
    base = cache.stage_dir("concept", k1) / "image.png"
    mask = leftover_hair_mask(base)
    req = ImageRequest(
        element=f"characters.{CID}.B_parts.head_bald{front}b",
        prompt=BALD_PROMPT,
        negative_prompt="",
        seed=recipe.characters[CID].seed * 1000 + 730 + front,
        method="edit",
        base_image=base,
        mask_png=mask,
    )
    tree = {"prompt": req.prompt, "mask": hashlib.sha256(mask).hexdigest(), "pass": 2}
    key = cache.stage_key("concept", tree, [k1], prov.name, prov.model, req.seed)
    return [PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req)]


def plan_hair_view(recipe: Recipe) -> list[PlannedCall]:
    prov = image_provider()
    ch = recipe.characters[CID]
    ref, k = _target_ref(recipe)
    req = ImageRequest(
        element=f"characters.{CID}.B_parts.hair_front",
        prompt=f"{recipe.style.shape_language}. {HAIR_ONLY.format(hair=ch.hair)}",
        negative_prompt=", ".join([*recipe.style.negative, "face", "person", "head", "mannequin", "eyes", "skin"]),
        seed=ch.seed * 1000 + 710,
        aspect="1x1",
        character_refs=(ref,),
    )
    tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect, "ref": "isolated-head-crop-1.1"}
    key = cache.stage_key("concept", tree, [k], prov.name, prov.model, req.seed)
    return [PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req)]


def run_images(recipe: Recipe, calls: list[PlannedCall], dry_run: bool, approve: bool) -> list[Path]:
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"B_parts images: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    for c in calls:
        print(f"  {c.element:<40} {'cached' if c not in todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if dry_run:
        return []
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        Image.open(io.BytesIO(img)).convert("RGB").save(d / "image.png")
        (d / "prompt.txt").write_text(c.request.prompt + "\n")
        cache.commit("concept", c.cache_key)
        print(f"  generated {c.element}")
    return [cache.stage_dir("concept", c.cache_key) / "image.png" for c in calls]


def _grey_square(path: Path, pad: float = 0.04) -> Path:
    """Square, lightly padded copy on the image's own background colour (image-to-3D input)."""
    im = Image.open(path).convert("RGB")
    side = int(max(im.size) * (1 + 2 * pad))
    sq = Image.new("RGB", (side, side), im.getpixel((6, 6)))
    sq.paste(im, ((side - im.width) // 2, (side - im.height) // 2))
    buf = io.BytesIO()
    sq.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png")


def clean_front(recipe: Recipe, front: int = 2) -> tuple[Path, str]:
    """Deterministic cleanup of the bald front: keep a hand-tuned skull/face/ears/neck silhouette,
    flat grey elsewhere (removes the hair Ideogram left behind the ears), and heal a stray strand on the
    forehead. Free; the head mesh's cache key carries CLEAN_VERSION."""
    import numpy as np
    from PIL import ImageFilter

    k = plan_bald2(recipe, front)[0].cache_key
    if not cache.has("concept", k):
        raise RuntimeError("run the `bald2` step first")
    a = np.asarray(Image.open(cache.stage_dir("concept", k) / "image.png").convert("RGB")).astype(float)
    n = a.shape[0]
    mx = a.max(2) / 255
    yy, xx = np.mgrid[0:n, 0:n] / n

    def ell(cx, cy, rx, ry):
        return ((xx - cx) / rx) ** 2 + ((yy - cy) / ry) ** 2 < 1

    skull = ell(0.513, 0.42, 0.262, 0.335) & ((yy < 0.42) | ((yy < 0.52) & (mx > 0.5)))
    face = ell(0.515, 0.53, 0.235, 0.25)
    ears = (ell(0.245, 0.535, 0.055, 0.095) & (mx > 0.5)) | ell(0.788, 0.54, 0.045, 0.088)
    t = np.clip((yy - 0.84) / 0.16, 0, 1)
    neck = (yy > 0.70) & (np.abs(xx - 0.51) < 0.072 + 0.30 * t**1.5)
    sil = skull | face | ears | neck
    jawhair = face & (yy > 0.66) & (mx < 0.42) & ~ell(0.515, 0.5, 0.2, 0.27)
    sil &= ~np.asarray(Image.fromarray(jawhair.astype("uint8") * 255).filter(ImageFilter.MaxFilter(5))).astype(bool)
    w = np.asarray(Image.fromarray(sil.astype("uint8") * 255).filter(ImageFilter.GaussianBlur(2.5))).astype(float)[..., None] / 255
    bg = np.median(np.concatenate([a[:40, :40].reshape(-1, 3), a[:40, -40:].reshape(-1, 3)]), 0)
    out = a * w + bg * (1 - w)
    r = (slice(230, 350), slice(300, 480))
    reg = np.asarray(Image.fromarray(out[r].astype("uint8")).filter(ImageFilter.MedianFilter(11))).astype(float)
    dark = out[r].max(2) < reg.max(2) - 12
    out[r][dark] = reg[dark]
    buf = io.BytesIO()
    Image.fromarray(out.clip(0, 255).astype("uint8")).save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), k


CLEAN_VERSION = 1


def plan_head(recipe: Recipe, front: int = 2) -> PlannedCall:
    img, k = clean_front(recipe, front)
    tree = {"front": f"head_bald{front}b", "clean": CLEAN_VERSION, "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [k], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.head", HEAD_USD_SINGLE, key, (img, tree))


def head_glb(recipe: Recipe, front: int = 2) -> Path:
    return cache.stage_dir("mesh", plan_head(recipe, front).cache_key) / "model.glb"


def run_head(recipe: Recipe, front: int, dry_run: bool, approve: bool) -> Path | None:
    from ..providers.fal import FalQueue, data_uri

    c = plan_head(recipe, front)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"B_parts head: {c.model} {'cached' if not todo else f'estimated {total:.2f} USD'}  {c.cache_key[:12]}")
    if dry_run:
        return None
    if todo:
        img, tree = c.request
        front_png = _grey_square(img)
        payload = {
            "image_url": data_uri(front_png),
            "generate_type": "Normal",
            "face_count": tree["faces"],
            "enable_pbr": tree["pbr"],
            "texture_resolution": tree["texture"],
            "texture_format": "png",
        }
        out = _fal_run(c, payload, recipe)
        d = cache.prepare("mesh", c.cache_key)
        (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
        (d / "front.png").write_bytes(front_png.read_bytes())
        (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
        cache.commit("mesh", c.cache_key)
        print("  generated head")
    return head_glb(recipe, front)


def _fal_run(c: PlannedCall, payload: dict, recipe: Recipe) -> dict:
    """One paid fal call; recorded in the ledger as soon as the request returns."""
    from ..providers.fal import FalQueue

    out = FalQueue(config()["fal"]).run(c.model, payload)
    ledger.record(c, recipe.scene_id)
    return out


def plan_hairmesh(recipe: Recipe, front: int = 2) -> PlannedCall:
    """Hair option (b): geometry-only image-to-3D of the SAME head crop with its hair (the bald head's
    source before the edit), so it lines up with the head; the hair shell is what lies outside the skull.
    (A hair-only Ideogram view was planned, but the Ideogram balance ran out.)"""
    views = {c.element.rsplit(".", 1)[1]: c.cache_key for c in plan_views(recipe)}
    hk = views[f"head_front{front}"]
    tree = {"view": f"head_front{front}", "crop": HEAD_CROP, "generate_type": "Geometry", "faces": 300000}
    key = cache.stage_key("mesh", tree, [hk], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.hair", GEOM_USD_SINGLE, key, (head_crop(recipe, front), tree))


def hairmesh_glb(recipe: Recipe, front: int = 2) -> Path:
    return cache.stage_dir("mesh", plan_hairmesh(recipe, front).cache_key) / "model.glb"


def run_hairmesh(recipe: Recipe, dry_run: bool, approve: bool) -> Path | None:
    from ..providers.fal import FalQueue, data_uri

    c = plan_hairmesh(recipe)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"B_parts hair mesh: {'cached' if not todo else f'estimated {total:.2f} USD'}  {c.cache_key[:12]}")
    if dry_run:
        return None
    if todo:
        img, tree = c.request
        sq = _grey_square(img)
        out = _fal_run(c, {"image_url": data_uri(sq), "generate_type": "Geometry", "face_count": tree["faces"]}, recipe)
        d = cache.prepare("mesh", c.cache_key)
        (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
        (d / "front.png").write_bytes(sq.read_bytes())
        (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
        cache.commit("mesh", c.cache_key)
    return hairmesh_glb(recipe)


# ------------------------------------------------------------------ head v2: likeness edits on fal (Ideogram balance is empty)
EDIT_MODEL = "fal-ai/nano-banana-pro/edit"
EDIT_USD = 0.15  # 1K/2K per image (fal model page, checked 2026-12-05)
FACE_EDIT = (
    "Edit the first image (a bald 3D animated-feature-film character head study on grey). Keep the same person, "
    "the same framing, camera, lighting, skin tone, freckles, plain grey background and the completely bald smooth "
    "scalp (no hair at all). Make her look more like the woman in the second image: a rounder, softer face with "
    "fuller apple cheeks and a softer rounder chin, a slightly shorter cute button nose, larger round eyes with "
    "hazel-green irises, softer, slightly thinner and lighter brown eyebrows, and a wide warm closed-mouth smile. "
    "Head perfectly level, looking straight into the camera, symmetric front view. Stylized 3D animated feature film look."
)
SIDE_EDIT = (
    "Show the same bald character head from the first image as an exact 90-degree SIDE PROFILE VIEW facing the LEFT "
    "edge of the image: same face, same rounded cheeks, nose, eyes, smile, same completely bald smooth scalp with no "
    "hair, same neck down to the collarbones, same scale, same lighting and plain grey background, head level. "
    "Stylized 3D animated feature film look."
)


def _fal_edit_call(element: str, prompt: str, images: list[Path], upstream: list[str], seed: int) -> PlannedCall:
    tree = {"prompt": prompt, "n_images": len(images), "resolution": "2K"}
    key = cache.stage_key("concept", tree, upstream, "fal", EDIT_MODEL, seed)
    return PlannedCall("fal", EDIT_MODEL, element, EDIT_USD, key, (prompt, images, seed))


def _run_edit(recipe: Recipe, c: PlannedCall, dry_run: bool, approve: bool) -> Path | None:
    from ..providers.fal import FalQueue, data_uri

    todo = [] if cache.has("concept", c.cache_key) else [c]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"  {c.element:<40} {'cached' if not todo else f'{total:.2f} USD'}  {c.cache_key[:12]}")
    if dry_run:
        return None
    if todo:
        prompt, images, seed = c.request
        out = _fal_run(c, {"prompt": prompt, "image_urls": [data_uri(p) for p in images], "num_images": 1,
                           "resolution": "2K", "output_format": "png", "seed": seed, "aspect_ratio": "1:1"}, recipe)
        d = cache.prepare("concept", c.cache_key)
        data = FalQueue.download(out["images"][0]["url"])
        Image.open(io.BytesIO(data)).convert("RGB").save(d / "image.png")
        (d / "prompt.txt").write_text(prompt + "\n")
        cache.commit("concept", c.cache_key)
    return cache.stage_dir("concept", c.cache_key) / "image.png"


def plan_face2(recipe: Recipe, variant: int) -> PlannedCall:
    base, k = clean_front(recipe, 2)
    ref, tk = _target_ref(recipe)
    return _fal_edit_call(f"characters.{CID}.B_parts.face2_v{variant}", FACE_EDIT, [base, ref], [k, f"clean{CLEAN_VERSION}", tk], 9100 + variant)


def plan_side2(recipe: Recipe, variant: int) -> PlannedCall:
    f = plan_face2(recipe, variant)
    if not cache.has("concept", f.cache_key):
        raise RuntimeError("run face2 first")
    return _fal_edit_call(f"characters.{CID}.B_parts.side2_v{variant}", SIDE_EDIT, [cache.stage_dir("concept", f.cache_key) / "image.png"], [f.cache_key], 9200 + variant)


def plan_head2(recipe: Recipe, variant: int) -> PlannedCall:
    f, s = plan_face2(recipe, variant), plan_side2(recipe, variant)
    tree = {"front": f"face2_v{variant}", "left": f"side2_v{variant}", "right": "mirror-of-left", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key, s.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.head2", HEAD_USD_MULTI, key, (f.cache_key, s.cache_key, tree))


def head2_glb(recipe: Recipe, variant: int) -> Path:
    return cache.stage_dir("mesh", plan_head2(recipe, variant).cache_key) / "model.glb"


def run_head2(recipe: Recipe, variant: int, dry_run: bool, approve: bool, c: PlannedCall | None = None) -> Path | None:
    from PIL import ImageOps

    from ..providers.fal import FalQueue, data_uri

    c = c or plan_head2(recipe, variant)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"B_parts head2: {'cached' if not todo else f'estimated {total:.2f} USD'}  {c.cache_key[:12]}")
    if dry_run or not todo:
        return None if dry_run else cache.stage_dir("mesh", c.cache_key) / "model.glb"
    fk, sk_, tree = c.request
    front = _grey_square(cache.stage_dir("concept", fk) / "image.png")
    left = _grey_square(cache.stage_dir("concept", sk_) / "image.png")
    buf = io.BytesIO()
    ImageOps.mirror(Image.open(left).convert("RGB")).save(buf, "PNG")
    right = cache.put_blob(buf.getvalue(), ".png")
    out = _fal_run(c, {"image_url": data_uri(front), "view_images": [{"view": "left", "image_url": data_uri(left)}, {"view": "right", "image_url": data_uri(right)}],
                       "generate_type": "Normal", "face_count": tree["faces"], "enable_pbr": tree["pbr"],
                       "texture_resolution": tree["texture"], "texture_format": "png"}, recipe)
    d = cache.prepare("mesh", c.cache_key)
    (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
    (d / "front.png").write_bytes(front.read_bytes())
    (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
    cache.commit("mesh", c.cache_key)
    return cache.stage_dir("mesh", c.cache_key) / "model.glb"


# ------------------------------------------------------------------ head v3: neutral mouth for face shape keys (B_parts3)
FACE3_EDIT = (
    "Edit this bald 3D animated-feature-film character head study. Keep the same woman, identity, framing, camera, "
    "lighting, skin tone, freckles, plain grey background and the completely bald smooth scalp (no hair at all). "
    "Change only: a NEUTRAL relaxed expression with the mouth closed, lips gently together, no smile, symmetric mouth; "
    "eyes about 15 percent larger with warm hazel-green irises and slightly heavier upper lids and lashes; thinner, "
    "softer, lighter brown eyebrows; a soft rosy blush on the round full cheeks. She is an adult woman of about 30, not "
    "a child. Head perfectly level, looking straight into the camera, symmetric front view."
)


def plan_face3(recipe: Recipe) -> PlannedCall:
    f2 = plan_face2(recipe, 1)
    return _fal_edit_call(f"characters.{CID}.B_parts.face3", FACE3_EDIT, [cache.stage_dir("concept", f2.cache_key) / "image.png"], [f2.cache_key], 9301)


def plan_side3(recipe: Recipe) -> PlannedCall:
    f = plan_face3(recipe)
    return _fal_edit_call(f"characters.{CID}.B_parts.side3", SIDE_EDIT.replace("smile", "neutral closed mouth"),
                          [cache.stage_dir("concept", f.cache_key) / "image.png"], [f.cache_key], 9302)


def plan_head3(recipe: Recipe) -> PlannedCall:
    f, s = plan_face3(recipe), plan_side3(recipe)
    tree = {"front": "face3", "left": "side3", "right": "mirror-of-left", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key, s.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.head3", HEAD_USD_MULTI, key, (f.cache_key, s.cache_key, tree))


# ------------------------------------------------------------------ head v4: from the 2D target's own face (B_parts4)
FACE4_EDIT = (
    "Image 1 shows an adult woman about 30 years old, a stylized 3D animated feature film character. Create a "
    "character head study of this SAME adult woman, keeping her exact adult face from image 1: the longer mid-face, "
    "defined cheekbones and jaw, her eye size and shape (not any larger), her bold dark brown eyebrows, her nose and "
    "her lips, her skin tone and freckles. Show her completely bald with a smooth round hairless scalp and both ears "
    "visible (no hair at all, no hat), a neutral relaxed expression with the mouth closed and the lips gently "
    "together, looking straight into the camera, head perfectly level, symmetric FRONT view, bare neck down to the "
    "collarbones, no clothing. Match the framing, head size and plain mid-grey studio background of image 2, soft "
    "even lighting. She is an adult woman about 30: not a child, not a teenager, no baby face, no oversized eyes."
)


def target_face_crop(recipe: Recipe) -> tuple[Path, str]:
    """The target's head and shoulders, upscaled 3x (the image model reads the face better large)."""
    k = target_key(recipe)
    im = Image.open(cache.stage_dir("concept", k) / "image.png").convert("RGB")
    c = im.crop((96, 0, 480, 384)).resize((1152, 1152), Image.LANCZOS)
    buf = io.BytesIO()
    c.save(buf, "PNG")
    return cache.put_blob(buf.getvalue(), ".png"), k


def plan_face4(recipe: Recipe, variant: int = 1) -> PlannedCall:
    tgt, k = target_face_crop(recipe)
    frame, fk = clean_front(recipe, 2)
    return _fal_edit_call(f"characters.{CID}.B_parts.face4_v{variant}", FACE4_EDIT, [tgt, frame], [k, fk, "crop96-480x3"], 9400 + variant)


def plan_head4(recipe: Recipe, variant: int = 1) -> PlannedCall:
    f = plan_face4(recipe, variant)
    tree = {"front": f"face4_v{variant}", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.head4", HEAD_USD_SINGLE, key, (f.cache_key, tree))


def run_head4(recipe: Recipe, variant: int, dry_run: bool, approve: bool, planner=None) -> Path | None:
    from ..providers.fal import FalQueue, data_uri

    c = (planner or plan_head4)(recipe, variant)
    todo = [] if cache.has("mesh", c.cache_key) else [c]
    total = ledger.check_cap(todo, CAP_USD, approve, recipe=recipe)
    print(f"B_parts head4: {'cached' if not todo else f'estimated {total:.2f} USD'}  {c.cache_key[:12]}")
    d = cache.stage_dir("mesh", c.cache_key)
    if dry_run or not todo:
        return None if dry_run else d / "model.glb"
    fk, tree = c.request
    front = _grey_square(cache.stage_dir("concept", fk) / "image.png")
    out = _fal_run(c, {"image_url": data_uri(front), "generate_type": "Normal", "face_count": tree["faces"], "enable_pbr": tree["pbr"],
                       "texture_resolution": tree["texture"], "texture_format": "png"}, recipe)
    d = cache.prepare("mesh", c.cache_key)
    (d / "model.glb").write_bytes(FalQueue.download(out["model_glb"]["url"]))
    (d / "front.png").write_bytes(front.read_bytes())
    (d / "result.json").write_text(json.dumps(out, indent=1, default=str))
    cache.commit("mesh", c.cache_key)
    return d / "model.glb"


# ------------------------------------------------------------------ head v5: the target's own smile kept (B_parts5)
FACE5_EDIT = FACE4_EDIT.replace(
    "a neutral relaxed expression with the mouth closed and the lips gently together",
    "her own warm resting expression from image 1: a wide, warm CLOSED-MOUTH smile (lips together, no teeth showing), "
    "the mouth corners turned up, the cheeks raised and rounded by the smile and smiling eyes with the lower eyelids pushed "
    "up slightly, eyes still open",
)
assert FACE5_EDIT != FACE4_EDIT


def plan_face5(recipe: Recipe, variant: int = 1) -> PlannedCall:
    tgt, k = target_face_crop(recipe)
    frame, fk = clean_front(recipe, 2)
    return _fal_edit_call(f"characters.{CID}.B_parts.face5_v{variant}", FACE5_EDIT, [tgt, frame], [k, fk, "crop96-480x3"], 9500 + variant)


def plan_head5(recipe: Recipe, variant: int = 1) -> PlannedCall:
    f = plan_face5(recipe, variant)
    tree = {"front": f"face5_v{variant}", "texture": "4k", "pbr": True, "faces": 300000}
    key = cache.stage_key("mesh", tree, [f.cache_key], "fal", HEAD_MODEL, None)
    return PlannedCall("fal", HEAD_MODEL, f"characters.{CID}.B_parts.head5", HEAD_USD_SINGLE, key, (f.cache_key, tree))



# ------------------------------------------------------------------ assembly spec (bpy-free; blender_parts builds it)

HEAD_H = 0.238  # chin to crown of the bald head (v1/v2)
HEAD3_H = 0.252  # v3: a touch larger on the Rodin body
# Proportions of the bald front image (fractions of the image height): crown, chin.
IMG_CROWN, IMG_CHIN = 0.085, 0.765
GROOM_VERSION = 11
KIT_VERSION = 1
# Per head version: crown/chin (fractions of the front image height), iris centres, facial midline,
# eye-opening width, eyeball size factor, mouth line (y, x0, x1) or None, chin-to-crown height.
HEADS = {
    2: {"img": (0.099, 0.775), "right": (0.3976, 0.461), "left": (0.617, 0.4586), "mid_x": 0.507, "open_w": 0.112, "eye_k": 0.95, "mouth": None, "h": HEAD_H},
    4: {"img": (0.1035, 0.776), "right": (0.392, 0.4555), "left": (0.621, 0.4545), "mid_x": 0.51, "open_w": 0.111, "eye_k": 1.0, "mouth": (0.656, 0.427, 0.590), "h": HEAD3_H,
        # her right brow (image left) as (x, y, half-thickness) fractions of the front image, inner end last; mirrored for the other
        "brow": ((0.312, 0.399, 0.006), (0.336, 0.369, 0.009), (0.373, 0.355, 0.011), (0.414, 0.356, 0.012), (0.450, 0.362, 0.013), (0.473, 0.372, 0.013))},
    5: {"img": (0.0854, 0.776), "right": (0.3986, 0.4607), "left": (0.6185, 0.458), "mid_x": 0.506, "open_w": 0.114, "eye_k": 1.0, "mouth": (0.6185, 0.386, 0.626), "h": HEAD3_H,
        "brow": ((0.316, 0.401, 0.006), (0.336, 0.373, 0.009), (0.373, 0.357, 0.011), (0.414, 0.357, 0.012), (0.450, 0.365, 0.013), (0.476, 0.380, 0.013)),
        # the painted brows (erased) and a gentler arch for the strand brows: inner ends level, not angled down
        "brow_paint": ((0.316, 0.399, 0.006), (0.336, 0.381, 0.010), (0.373, 0.362, 0.011), (0.414, 0.368, 0.012), (0.450, 0.377, 0.013), (0.478, 0.379, 0.011)),
        # the strand brows on the painted brows' centreline, two thirds of their thickness, inner ends level
        # v7: fairly straight with a gentle arch, medium thickness, on the painted brows' centreline
        "brow_v7": ((0.318, 0.393, 0.004), (0.336, 0.379, 0.007), (0.373, 0.366, 0.009), (0.414, 0.368, 0.0095), (0.450, 0.373, 0.0095), (0.474, 0.375, 0.009)),
        "brow_mid": ((0.318, 0.398, 0.003), (0.336, 0.381, 0.005), (0.373, 0.363, 0.006), (0.414, 0.368, 0.0065), (0.450, 0.375, 0.0065), (0.474, 0.376, 0.006)),
        "brow_soft": ((0.318, 0.392, 0.005), (0.340, 0.369, 0.007), (0.375, 0.356, 0.008), (0.414, 0.357, 0.008), (0.448, 0.363, 0.008), (0.472, 0.368, 0.007)),
        # upper lid line of her right eye (image left), outer corner first; mirrored for the other
        "lid": ((0.320, 0.449, 0.0015), (0.345, 0.437, 0.002), (0.380, 0.430, 0.002), (0.415, 0.433, 0.002), (0.442, 0.446, 0.0015)),
        "cheeks": ((0.345, 0.535), (0.667, 0.535))},
    3: {"img": (0.0986, 0.7775), "right": (0.40, 0.46), "left": (0.62, 0.46), "mid_x": 0.51, "open_w": 0.1125, "eye_k": 1.0, "mouth": (0.6525, 0.425, 0.59), "h": HEAD3_H},
}


def rodin_body_glb(recipe: Recipe) -> Path:
    from ..fidelity import lookdev_dir

    meta = json.loads((lookdev_dir(recipe, "ada") / "A_rodin25" / "candidate.json").read_text())
    return cache.STUDIO_ROOT / meta["source"] if not Path(meta["source"]).is_absolute() else Path(meta["source"])


def assemble_key(S: dict, upstream: tuple[str, str]) -> str:
    """Content key of an assembled candidate: its settings, the groom and kit code versions, the head's
    measured proportions, and the body and head mesh stage directories it is built from."""
    hv = HEADS.get(S["head_v"], {"img": (IMG_CROWN, IMG_CHIN), "h": HEAD_H, "mouth": None})
    tree = {"settings": json.loads(json.dumps(S, default=str)), "groom_code": GROOM_VERSION, "kit": KIT_VERSION, "heads": json.loads(json.dumps(hv, default=str))}
    return cache.stage_key("assemble", tree, list(upstream), "", "sprint-B", None)


def assemble_inputs(recipe: Recipe, S: dict) -> tuple[Path, Path]:
    """The body and head meshes a candidate's settings assemble (their stage directories key the result)."""
    from ..characters import rigged_glb

    hv = S.get("head_variant", 1)
    body = rodin_body_glb(recipe) if S["body"] == "rodin" else rigged_glb(recipe, CID)
    head = {1: lambda: head_glb(recipe, S.get("front", 2)), 2: lambda: head2_glb(recipe, 1),
            3: lambda: cache.stage_dir("mesh", plan_head3(recipe).cache_key) / "model.glb",
            4: lambda: cache.stage_dir("mesh", plan_head4(recipe, hv).cache_key) / "model.glb",
            5: lambda: cache.stage_dir("mesh", plan_head5(recipe, hv).cache_key) / "model.glb"}[S["head_v"]]()
    return body, head


def recipe_assemble_key(recipe: Recipe, S: dict) -> str:
    """The `assemble` key the recipe's settings give today (5:4:7d drift check)."""
    body, head = assemble_inputs(recipe, S)
    return assemble_key(S, (body.parent.name, head.parent.name))

def spent() -> float:
    if not ledger.LEDGER.exists():
        return 0.0
    rows = [json.loads(l) for l in ledger.LEDGER.read_text().splitlines() if l.strip()]
    return round(sum(r["est_usd"] for r in rows if ".B_parts." in r["element"]), 4)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser("parts")
    p.add_argument("step", choices=["views", "bald", "bald2", "face2", "side2", "head2", "face3", "side3", "head3", "face4", "head4", "face5", "head5", "head", "hairview", "hairmesh", "assemble", "spent"])
    p.add_argument("--front", type=int, default=2)
    p.add_argument("--hair", choices=["curves", "mesh"], default="curves")
    p.add_argument("--variant", type=int, action="append", default=None)
    p.add_argument("--head", type=int, default=2, help="head version: 1 (Ideogram bald edit) or 2 (likeness edit, multi-view)")
    p.add_argument("--no-kit", action="store_true")
    p.add_argument("--body", choices=["rodin", "baseline"], default="rodin")
    p.add_argument("--name", default="B_parts3", help="assemble: the candidate variant characters.ada.candidates.<name> in the recipe (5:4:7d)")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--approve", action="store_true")
    a = p.parse_args(argv)
    r = _recipe()
    a.variant = a.variant or [1]
    if a.step != "spent":
        print(f"sprint B spent so far: {spent():.2f} USD")
    if a.step == "views":
        for path in run_images(r, plan_views(r), a.dry_run, a.approve):
            print(path)
    elif a.step == "bald":
        for path in run_images(r, plan_bald(r, a.front), a.dry_run, a.approve):
            print(path)
    elif a.step == "bald2":
        for path in run_images(r, plan_bald2(r, a.front), a.dry_run, a.approve):
            print(path)
    elif a.step in ("face2", "side2"):
        plan = plan_face2 if a.step == "face2" else plan_side2
        for v in a.variant:
            print(_run_edit(r, plan(r, v), a.dry_run, a.approve))
    elif a.step == "face3":
        print(_run_edit(r, plan_face3(r), a.dry_run, a.approve))
    elif a.step == "side3":
        print(_run_edit(r, plan_side3(r), a.dry_run, a.approve))
    elif a.step == "head3":
        print(run_head2(r, 0, a.dry_run, a.approve, plan_head3(r)))
    elif a.step == "face4":
        for v in a.variant:
            print(_run_edit(r, plan_face4(r, v), a.dry_run, a.approve))
    elif a.step == "face5":
        for v in a.variant:
            print(_run_edit(r, plan_face5(r, v), a.dry_run, a.approve))
    elif a.step == "head5":
        print(run_head4(r, a.variant[0], a.dry_run, a.approve, planner=plan_head5))
    elif a.step == "head4":
        print(run_head4(r, a.variant[0], a.dry_run, a.approve))
    elif a.step == "head2":
        print(run_head2(r, a.variant[0], a.dry_run, a.approve))
    elif a.step == "hairview":
        for path in run_images(r, plan_hair_view(r), a.dry_run, a.approve):
            print(path)
    elif a.step == "head":
        print(run_head(r, a.front, a.dry_run, a.approve))
    elif a.step == "hairmesh":
        print(run_hairmesh(r, a.dry_run, a.approve))
    elif a.step == "assemble":
        from .. import variants
        from . import blender_parts

        try:
            S = variants.parts_settings(r, CID, a.name, build=True)
        except (KeyError, variants.LegacyVariant) as e:
            raise SystemExit(f"parts: {e.args[0]}") from e
        print(blender_parts.assemble(r, a.name, S))
    else:
        print(f"{spent():.2f} USD")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
