"""Fidelity sprint candidate A: one-shot multi-view image-to-3D of a character.

Implements 5:4:7f (with 5:4:7a, 5:4:7d, 5:4:10a, 5:4:10c). Ideogram v3, character-referenced
to the isolated target crop, paints full-body A-pose views; the picked views go in one call
each to a fal multi-view image-to-3D model. Every result is content-addressed in the cache
(views under `concept`, meshes under `mesh`), so nothing is paid for twice; every paid call is
ledgered, a dry-run estimate is always printed first, and each run is held to the per-run cap.

    uv run python -m dma_studio.sprint.oneshot views  [--dry-run]
    uv run python -m dma_studio.sprint.oneshot mesh --model hunyuan36 --pick front=1 --pick back=2 ... [--dry-run]
"""

from __future__ import annotations

import argparse
import io
import json
from pathlib import Path
from typing import Any

from PIL import Image

from .. import cache, contact, ledger
from ..providers import ImageRequest, PlannedCall, image_provider
from ..providers.fal import FalQueue, data_uri
from ..providers import config
from ..recipe import Recipe, load

SCENE = "castle_library_cafe"
SPRINT_CAP_USD = 9.00  # this candidate's total budget
RUN_CAP_USD = 3.00

VIEWS: dict[str, str] = {
    "front": "front view, she faces the camera directly, neutral friendly expression",
    "back": "back view seen from directly behind her: we see the back of her head and hair and the back of her coat; her face is not visible",
    "left": "exact side profile view of her left side: her whole body faces toward the left edge of the image, we see only her left side",
    "right": "exact side profile view of her right side: her whole body faces toward the right edge of the image, we see only her right side",
    "left_front": "three-quarter view: her body is turned 45 degrees so she faces toward the left side of the image, both eyes visible",
}

VIEW_PROMPT = (
    "Full-body {view} of ONE adult woman standing alone, centred, on a plain smooth light grey studio background, "
    "head to toe with both feet visible and empty space above her head and below her feet. Neutral A-pose: standing "
    "straight, arms held straight down and slightly away from the body at about 30 degrees, hands open and relaxed "
    "with separated fingers, feet slightly apart. Eye-level camera, long lens, even soft studio lighting, no cast "
    "shadows. Exactly the same character, face, hair and outfit as the reference character. The coat is worn open "
    "over the sweater, the scarf hangs down the front. No bag, no props, no text. Character: {text}"
)

MODELS: dict[str, dict[str, Any]] = {
    "hunyuan36": {"model": "hunyuan-3d/v3.6/image-to-3d", "usd": 2.00,
                  "views": ["front", "back", "left", "right", "left_front"]},
    # The labelled-view request with PBR and a three-quarter view kept failing upstream (HTTP 504).
    "hunyuan36lite": {"model": "hunyuan-3d/v3.6/image-to-3d", "usd": 2.00, "views": ["front", "back", "left", "right"]},
    "meshy71": {"model": "meshy/v7.1/multi-image-to-3d", "usd": 1.40,  # 1.20 textured + 0.20 rigging
                "views": ["front", "left_front", "left", "back"]},
    "rodin25": {"model": "fal-ai/hyper3d/rodin/v2.5", "usd": 1.20,  # 0.40 + 0.80 HighPack
                "views": ["front", "left_front", "left", "back", "right"]},
}


def _iso(recipe: Recipe, cid: str) -> tuple[Path, str]:
    iso = cache.read_lock(recipe.scene_id).get(f"characters.{cid}", {}).get("concept.isolated")
    if not iso or not cache.has("concept", iso):
        raise RuntimeError(f"characters.{cid}: no isolated target crop pinned")
    return cache.stage_dir("concept", iso) / "image.png", iso


def plan_views(recipe: Recipe, cid: str, variants: int = 2, views: list[str] | None = None) -> list[PlannedCall]:
    prov = image_provider()
    ch = recipe.characters[cid]
    ref, iso = _iso(recipe, cid)
    neg = ", ".join([*recipe.style.negative, "child", "chibi", "big head", "cropped", "cut off feet", "hands in pockets",
                     "two people", "bag", "handbag", "turnaround sheet", "multiple views", "shadow"])
    calls = []
    for i, (view, words) in enumerate(VIEWS.items()):
        if views and view not in views:
            continue
        for v in range(1, variants + 1):
            req = ImageRequest(
                element=f"characters.{cid}.sprintA.{view}{v}",
                prompt=f"{recipe.style.prefix()} {VIEW_PROMPT.format(view=words, text=ch.sheet_text())}",
                negative_prompt=neg,
                seed=ch.seed * 100 + 70 + i * 4 + v,
                aspect="9x16",
                character_refs=(ref,),
            )
            tree = {"sprint": "A", "prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect}
            key = cache.stage_key("concept", tree, [iso], prov.name, prov.model, req.seed)
            calls.append(PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req))
    return calls


def sprint_spent() -> float:
    if not ledger.LEDGER.exists():
        return 0.0
    rows = [json.loads(l) for l in ledger.LEDGER.read_text().splitlines() if l.strip()]
    return round(sum(r["est_usd"] for r in rows if ".sprintA." in r["element"]), 4)


def _gate(todo: list[PlannedCall], dry_run: bool) -> bool:
    total = ledger.check_cap(todo, RUN_CAP_USD, False)
    spent = sprint_spent()
    print(f"  estimate {total:.2f} USD this run; sprint A spent {spent:.2f} of {SPRINT_CAP_USD:.2f} USD; "
          f"scene total {ledger.total_spent(SCENE):.2f} USD")
    if spent + total > SPRINT_CAP_USD + 1e-9:
        raise ledger.OverCap(f"sprint A cap: {spent:.2f} + {total:.2f} > {SPRINT_CAP_USD:.2f} USD")
    return not dry_run and bool(todo)


def run_views(recipe: Recipe, cid: str, dry_run: bool, variants: int = 2, views: list[str] | None = None) -> Path:
    calls = plan_views(recipe, cid, variants, views)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    print(f"sprint A views: {len(calls)} planned, {len(todo)} to generate")
    for c in calls:
        print(f"  {c.element:<34} {'cached' if c not in todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if _gate(todo, dry_run):
        prov = image_provider()
        for c in todo:
            img = prov.generate(c.request)
            ledger.record(c, recipe.scene_id)
            d = cache.prepare("concept", c.cache_key)
            buf = io.BytesIO()
            Image.open(io.BytesIO(img)).save(buf, "PNG")
            (d / "image.png").write_bytes(buf.getvalue())
            (d / "prompt.txt").write_text(c.request.prompt + "\n")
            cache.commit("concept", c.cache_key)
            print(f"  generated {c.element}")
    from ..fidelity import lookdev_dir

    panels = [(c.element.split(".", 3)[3], Image.open(cache.stage_dir("concept", c.cache_key) / "image.png"))
              for c in calls if cache.has("concept", c.cache_key)]
    out = lookdev_dir(recipe, cid) / "A_views.jpg"
    return contact.sheet(panels, f"{cid}: sprint A multi-view inputs", "Ideogram v3, character-referenced to the isolated target crop",
                         out, cols=variants * 3, cell_w=300) if panels else out


# Ideogram's character reference keeps the face toward the camera and drifts the outfit off the
# front view, so the second view set rotates the character with an instruction image editor:
# first a clean A-pose front from the target crop, then every other view from that front.
NB_MODEL = "fal-ai/nano-banana-pro/edit"
NB_USD = 0.15  # per image at 1K/2K
NB_FRONT = (
    "Redraw exactly this character, unchanged: same face, eyes, smile, hair, proportions and outfit, every garment "
    "and colour identical (knee-length mustard shearling coat worn open with cream fleece collar and cuffs, coral "
    "chunky knit scarf hanging down the front, grey knit turtleneck sweater, charcoal skirt, dark grey tights, tan "
    "leather ankle boots), in the same stylized 3D animated feature film rendering. Show her full body head to toe, "
    "centred, standing in a neutral A-pose facing the camera: arms straight down and slightly away from the body, "
    "hands open and empty with separated fingers, feet slightly apart. Remove the bag. Plain flat light grey studio "
    "background, soft even lighting, no shadows, no text. Orthographic-looking eye-level camera."
)
NB_VIEWS: dict[str, str] = {
    "back": "seen from directly behind: we see the back of her head and hair, the back of the coat and the backs of "
            "her legs and boots. Her face is not visible at all.",
    "left": "seen exactly from her left side, a strict 90 degree side profile: she faces the left edge of the image, "
            "only her left arm and left side are visible, her nose points left.",
    "right": "seen exactly from her right side, a strict 90 degree side profile: she faces the right edge of the image, "
             "only her right arm and right side are visible, her nose points right.",
    "left_front": "seen from 45 degrees to her left, a three-quarter front view: her body and face are turned toward "
                  "the left side of the image.",
}
NB_TURN = (
    "This is a character turnaround. Show exactly the same character as in the first image, in exactly the same "
    "A-pose, outfit, colours, proportions, hair and rendering style, full body head to toe, centred, on the same plain "
    "flat light grey background, but with the camera moved so she is {view} Keep every garment identical: the open "
    "mustard shearling coat with cream fleece collar and cuffs, coral knit scarf, grey sweater, charcoal skirt, dark "
    "grey tights, tan ankle boots. Same scale and framing as the first image. No text, no shadows."
)


def plan_nb(recipe: Recipe, cid: str, front_pick: int | None, variants: int = 2, views: list[str] | None = None) -> list[PlannedCall]:
    ref, iso = _iso(recipe, cid)
    seed0 = recipe.characters[cid].seed * 100
    calls = []
    fronts = []
    for v in range(1, max(variants, front_pick or 0) + 1):
        tree = {"sprint": "A", "prompt": NB_FRONT, "aspect": "9:16", "resolution": "2K"}
        key = cache.stage_key("concept", tree, [iso], "fal", NB_MODEL, seed0 + 90 + v)
        fronts.append(PlannedCall("fal", NB_MODEL, f"characters.{cid}.sprintA.nb_front{v}", NB_USD, key, (NB_FRONT, [ref], seed0 + 90 + v)))
    if not views or "front" in views:
        calls += fronts[:variants]
    if front_pick:
        fk = fronts[front_pick - 1].cache_key
        fimg = cache.stage_dir("concept", fk) / "image.png"
        for i, (view, words) in enumerate(NB_VIEWS.items()):
            if views and view not in views:
                continue
            prompt = NB_TURN.format(view=words)
            for v in range(1, variants + 1):
                seed = seed0 + 100 + i * 4 + v
                tree = {"sprint": "A", "prompt": prompt, "aspect": "9:16", "resolution": "2K"}
                key = cache.stage_key("concept", tree, [fk, iso], "fal", NB_MODEL, seed)
                calls.append(PlannedCall("fal", NB_MODEL, f"characters.{cid}.sprintA.nb_{view}{v}", NB_USD, key, (prompt, [fimg, ref], seed)))
    return calls


def run_nb(recipe: Recipe, cid: str, front_pick: int | None, dry_run: bool, variants: int = 2, views: list[str] | None = None) -> Path:
    calls = plan_nb(recipe, cid, front_pick, variants, views)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    print(f"sprint A nano-banana views (front pick {front_pick}): {len(calls)} planned, {len(todo)} to generate")
    for c in calls:
        print(f"  {c.element:<38} {'cached' if c not in todo else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if _gate(todo, dry_run):
        q = FalQueue(config()["fal"])
        for c in todo:
            prompt, refs, seed = c.request
            out = q.run(NB_MODEL, {"prompt": prompt, "image_urls": [data_uri(p) for p in refs], "num_images": 1,
                                   "aspect_ratio": "9:16", "resolution": "2K", "output_format": "png", "seed": seed})
            ledger.record(c, recipe.scene_id)
            imgs = out.get("images") or []
            if not imgs:
                print(f"  {c.element}: no image ({out.get('description', '')[:200]})")
                continue
            d = cache.prepare("concept", c.cache_key)
            buf = io.BytesIO()
            Image.open(io.BytesIO(q.download(imgs[0]["url"]))).convert("RGB").save(buf, "PNG")
            (d / "image.png").write_bytes(buf.getvalue())
            (d / "prompt.txt").write_text(prompt + "\n")
            cache.commit("concept", c.cache_key)
            print(f"  generated {c.element}")
    from ..fidelity import lookdev_dir

    panels = [(c.element.split(".", 3)[3], Image.open(cache.stage_dir("concept", c.cache_key) / "image.png"))
              for c in plan_nb(recipe, cid, front_pick, variants) if cache.has("concept", c.cache_key)]
    out = lookdev_dir(recipe, cid) / "A_views_nb.jpg"
    return contact.sheet(panels, f"{cid}: sprint A multi-view inputs (Nano Banana Pro edit)", "front from the target crop; other views turned from the picked front",
                         out, cols=min(len(panels), 5), cell_w=300) if panels else out


def _parse_picks(picks: list[str]) -> dict[str, tuple[str, int, bool]]:
    """`view=N`, `view=srcview:N`, or `view=srcview:N:m` (mirrored, e.g. a left profile from a right one)."""
    out = {}
    for p in picks:
        view, src = p.split("=", 1)
        parts = src.split(":")
        if len(parts) == 1:
            parts = [view, *parts]
        out[view] = (parts[0], int(parts[1]), len(parts) > 2 and parts[2] == "m")
    return out


def _prep(path: Path, mirror: bool = False) -> Path:
    """Pad to a square on the image's own background and store as a high-quality JPEG blob."""
    im = Image.open(path).convert("RGB")
    if mirror:
        im = im.transpose(Image.FLIP_LEFT_RIGHT)
    side = max(im.size)
    sq = Image.new("RGB", (side, side), im.getpixel((4, 4)))
    sq.paste(im, ((side - im.width) // 2, (side - im.height) // 2))
    buf = io.BytesIO()
    sq.save(buf, "JPEG", quality=95)
    return cache.put_blob(buf.getvalue(), ".jpg")


def _payload(name: str, images: dict[str, str], height: float) -> dict[str, Any]:
    order = MODELS[name]["views"]
    if name == "hunyuan36lite":
        return {"image_url": images["front"],
                "view_images": [{"view": v, "image_url": images[v]} for v in order[1:] if v in images],
                "generate_type": "Normal", "texture_resolution": "4k", "face_count": 300000}
    if name == "hunyuan36":
        return {"image_url": images["front"],
                "view_images": [{"view": v, "image_url": images[v]} for v in order[1:] if v in images],
                "generate_type": "Normal", "texture_resolution": "4k", "enable_pbr": True, "face_count": 300000}
    if name == "meshy71":
        return {"image_urls": [images[v] for v in order if v in images][:4], "should_texture": True, "enable_pbr": True,
                "topology": "quad", "target_polycount": 150000, "should_remesh": True, "geometry_resolution": "2k",
                "symmetry_mode": "auto", "pose_mode": "a-pose", "enable_rigging": True, "include_fingers": False,
                "rigging_height_meters": height, "enable_safety_checker": True}
    if name == "rodin25":
        return {"image_urls": [images[v] for v in order if v in images][:5], "material": "PBR", "TAPose": True,
                "quality_mesh_option": "18K Quad", "addons": {"high_pack": True}, "geometry_file_format": "glb"}
    raise ValueError(name)


def plan_mesh(recipe: Recipe, cid: str, name: str, picks: dict[str, tuple[str, int, bool]]) -> PlannedCall:
    spec = MODELS[name]
    fp = picks.get("front", ("", 0, False))
    nb = plan_nb(recipe, cid, fp[1] if fp[0] == "nb_front" else None)
    by_el = {c.element.split(".", 3)[3]: c for c in [*plan_views(recipe, cid), *nb]}
    view_keys, images = {}, {}
    for v in spec["views"]:
        if v not in picks:
            continue
        sv, n, mirror = picks[v]
        c = by_el[f"{sv}{n}"]
        if not cache.has("concept", c.cache_key):
            raise RuntimeError(f"view {sv}{n} has not been generated")
        view_keys[v] = c.cache_key + (":mirror" if mirror else "")
        images[v] = _prep(cache.stage_dir("concept", c.cache_key) / "image.png", mirror)
    if "front" not in images:
        raise RuntimeError("a front view pick is required")
    h = recipe.characters[cid].height
    shape = _payload(name, {v: f"<{v}>" for v in images}, h)
    key = cache.stage_key("mesh", {"sprint": "A", "payload": shape}, [view_keys[v] for v in sorted(view_keys)], "fal", spec["model"], None)
    return PlannedCall("fal", spec["model"], f"characters.{cid}.sprintA.{name}", spec["usd"], key, (images, view_keys, h))


def fal_upload(path: Path) -> str:
    """Upload a local image to fal's CDN and return its URL (some backends reject data URIs)."""
    import httpx

    from ..providers.secrets import secret

    cfg = config()["fal"]
    headers = {"Authorization": f"Key {secret(cfg['secret'], cfg['gcp_project'])}"}
    ctype = "image/jpeg" if path.suffix.lower() in (".jpg", ".jpeg") else "image/png"
    last = ""
    with httpx.Client(timeout=120) as c:
        for base in ("https://rest.alpha.fal.ai", "https://rest.fal.ai"):
            r = c.post(f"{base}/storage/upload/initiate", params={"storage_type": "fal-cdn-v3"}, headers=headers,
                       json={"content_type": ctype, "file_name": path.name})
            if r.status_code >= 300:
                last = f"{base} HTTP {r.status_code}: {r.text[:200]}"
                continue
            j = r.json()
            put = c.put(j["upload_url"], content=path.read_bytes(), headers={"Content-Type": ctype})
            put.raise_for_status()
            return j["file_url"]
    raise RuntimeError(f"fal upload failed: {last}")


def _files(q: FalQueue, out: dict[str, Any]) -> dict[str, bytes]:
    files: dict[str, bytes] = {}
    for k in ("model_glb", "rigged_character_glb", "model_mesh"):
        v = out.get(k)
        if isinstance(v, dict) and v.get("url"):
            files[f"{k}.glb"] = q.download(v["url"])
    if not files:
        glb = ((out.get("model_urls") or {}).get("glb") or {}).get("url")
        if glb:
            files["model_glb.glb"] = q.download(glb)
    if not files:
        raise RuntimeError(f"no GLB in result (keys: {sorted(out)})")
    return files


def run_mesh(recipe: Recipe, cid: str, name: str, picks: list[str], dry_run: bool) -> Path | None:
    c = plan_mesh(recipe, cid, name, _parse_picks(picks))
    images, view_keys, h = c.request
    cached = cache.has("mesh", c.cache_key)
    print(f"sprint A mesh {name}: {c.model}, views {', '.join(f'{v}={k[:8]}' for v, k in view_keys.items())}")
    print(f"  {'cached' if cached else f'{c.est_usd:.2f} USD'}  {c.cache_key[:12]}")
    if _gate([] if cached else [c], dry_run):
        q = FalQueue(config()["fal"])
        import time

        t0 = time.perf_counter()
        enc = fal_upload if name.startswith("hunyuan") else data_uri
        out = q.run(c.model, _payload(name, {v: enc(p) for v, p in images.items()}, h), timeout_s=3600)
        ledger.record(c, recipe.scene_id)
        files = _files(q, out)
        d = cache.prepare("mesh", c.cache_key)
        for fn, data in files.items():
            (d / fn).write_bytes(data)
        (d / "result.json").write_text(json.dumps({**out, "_seconds": round(time.perf_counter() - t0, 1)}, indent=1, default=str))
        (d / "views.json").write_text(json.dumps(view_keys, indent=1))
        cache.commit("mesh", c.cache_key)
        print(f"  generated in {time.perf_counter() - t0:.0f} s: {sorted(files)}")
    if not cache.has("mesh", c.cache_key):
        return None
    d = cache.stage_dir("mesh", c.cache_key)
    for fn in ("rigged_character_glb.glb", "model_glb.glb", "model_mesh.glb"):
        if (d / fn).exists():
            print(f"  glb: {d / fn}")
            return d / fn
    return None


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="oneshot", description="fidelity sprint candidate A (Bible 5:4:7f)")
    ap.add_argument("step", choices=["views", "nbviews", "mesh"])
    ap.add_argument("--front", type=int, help="for nbviews: the picked nb_front variant to turn")
    ap.add_argument("--only", default="ada")
    ap.add_argument("--variants", type=int, default=2)
    ap.add_argument("--view", action="append", help="for views: limit to these views")
    ap.add_argument("--model", choices=sorted(MODELS))
    ap.add_argument("--pick", action="append", default=[], help="for mesh: view=N or view=srcview:N")
    ap.add_argument("--dry-run", action="store_true")
    a = ap.parse_args(argv)
    r = load(SCENE)
    if a.step == "views":
        print(run_views(r, a.only, a.dry_run, a.variants, a.view))
    elif a.step == "nbviews":
        print(run_nb(r, a.only, a.front, a.dry_run, a.variants, a.view))
    else:
        if not a.model:
            ap.error("mesh needs --model")
        run_mesh(r, a.only, a.model, a.pick, a.dry_run)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
