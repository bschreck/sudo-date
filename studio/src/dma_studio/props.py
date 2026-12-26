"""`studio props`: isolated prop concepts, then image-to-3D meshes (5:4:5a).

Implements 5:4:5a, 5:4:3a, 5:4:3b, 5:4:10, 5:4:10a. Props that share a prompt
and seed share one concept and one mesh (they are instanced), so a dry run
prints one paid call per distinct piece. Results are pinned in scene.lock under
the prop's path; the assembly uses a pinned mesh in place of the grey-box.
"""

from __future__ import annotations

import io
import json
from pathlib import Path

from PIL import Image

from . import cache, contact, ledger
from .providers import ImageRequest, PlannedCall, config, image_provider
from .recipe import Prop, Recipe, scene_dir

PROP_TEMPLATE = 2  # 2: prop-only style prefix, no setting materials (books leaked into every prop)
NORM_VERSION = 1  # bump when blender/meshnorm.py changes its output
PROP_PROMPT = (
    "A single {prompt}, shown alone as an isolated product shot: the whole object fully in frame and centred, "
    "seen from the front at a slight three-quarter angle from slightly above, on a plain light grey seamless studio "
    "background, soft even lighting, no cast shadow, nothing else in the image, no text, no lettering, no people."
)


def _ids(recipe: Recipe, only: list[str] | None) -> list[str]:
    ids = list(recipe.props)
    return [i for i in ids if not only or i in only]


def concept_request(recipe: Recipe, pid: str, prop: Prop, variant: int = 1) -> ImageRequest:
    return ImageRequest(
        element=f"props.{pid}",
        prompt=f"{recipe.style.prop_prefix()} {PROP_PROMPT.format(prompt=prop.prompt)}",
        negative_prompt=", ".join(
            [*recipe.style.negative, "multiple objects", "room", "scene", "people", "text"]
            + ([] if "book" in prop.prompt.lower() else ["books", "book stack", "bookshelf"])
        ),
        seed=prop.seed * 100 + variant,
        aspect="1x1",
    )


def plan_concepts(recipe: Recipe, only: list[str] | None) -> list[tuple[PlannedCall, list[tuple[str, int]]]]:
    """One planned call per distinct (prompt, seed, variant), with the (prop, variant) pairs that share it."""
    prov = image_provider()
    lock = cache.read_lock(recipe.scene_id)
    seen: dict[str, tuple[PlannedCall, list[tuple[str, int]]]] = {}
    for pid in _ids(recipe, only):
        prop = recipe.props[pid]
        pins = lock.get(f"props.{pid}", {})
        for v in range(1, prop.variants + 1):
            req = concept_request(recipe, pid, prop, v)
            tree = {"template": PROP_TEMPLATE, "prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect}
            key = cache.stage_key("concept", tree, [], prov.name, prov.model, req.seed)
            pinned = pins.get(f"concept.v{v}")
            if pinned and cache.has("concept", pinned):
                key = pinned  # generated concepts stay pinned until `studio regen` (5:4:3b)
            if key in seen:
                seen[key][1].append((pid, v))
                continue
            seen[key] = (PlannedCall(prov.name, prov.model, f"props.{pid}", prov.estimate(req), key, req), [(pid, v)])
    return list(seen.values())


def run_concepts(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool) -> Path | None:
    planned = plan_concepts(recipe, only)
    calls = [c for c, _ in planned]
    users = {c.cache_key: u for c, u in planned}
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"prop concepts: {len(calls)} distinct, {len(todo)} to generate, estimated {total:.2f} USD")
    for c in calls:
        who = ", ".join(p for p, _ in users[c.cache_key])
        print(f"  {c.element:<28} {'cached' if c not in todo else f'{c.est_usd:.2f} USD':>9}  used by {who}")
    if dry_run:
        return None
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
    lock = cache.read_lock(recipe.scene_id)
    upd: dict[str, dict[str, str]] = {}
    for c in calls:
        for pid, v in users[c.cache_key]:
            entry = upd.setdefault(f"props.{pid}", dict(lock.get(f"props.{pid}", {})))
            entry[f"concept.v{v}"] = c.cache_key
            if v == (recipe.props[pid].pick or 1):
                entry["concept"] = c.cache_key
    cache.write_lock(recipe.scene_id, upd)
    panels = [(c.element.replace("props.", ""), Image.open(cache.stage_dir("concept", c.cache_key) / "image.png")) for c in calls]
    out = scene_dir(recipe.scene_id) / "look" / "prop_concepts.jpg"
    return contact.sheet(panels, f"{recipe.title}: prop concepts", "isolated, for image-to-3D (5:4:5a)", out, cols=4, cell_w=420)


def _mesh_provider(tier: str | None = None):
    """The default image-to-3D tier, or a named one from [mesh.tiers] (5:4:5c)."""
    from .providers.fal import FalMesh

    cfg = config()
    sel = dict(cfg["mesh"])
    tiers = sel.pop("tiers", {})
    if tier is not None:
        if tier not in tiers:
            raise SystemExit(f"studio: unknown mesh tier {tier!r} (have {', '.join(tiers)})")
        sel.update(tiers[tier])
    return FalMesh(cfg["fal"], sel)


def mesh_key(concept_key: str, prop: Prop, prov) -> str:
    return cache.stage_key("mesh", {"normalize": NORM_VERSION, "tris": prop.mesh_tris}, [concept_key], prov.name, prov.model, 0)


def plan_meshes(recipe: Recipe, only: list[str] | None, require_concepts: bool = True, tier: str | None = None) -> list[PlannedCall]:
    """One call per distinct (concept, tier); `tier` overrides every prop's own `mesh_tier`."""
    provs: dict[str | None, object] = {}
    lock = cache.read_lock(recipe.scene_id)
    seen: dict[str, PlannedCall] = {}
    concepts = {pv: c.cache_key for c, u in plan_concepts(recipe, only) for pv in u} if not require_concepts else {}
    for pid in _ids(recipe, only):
        prop = recipe.props[pid]
        ck = lock.get(f"props.{pid}", {}).get("concept")
        if not ck or not cache.has("concept", ck):
            if require_concepts:
                continue
            ck = concepts.get((pid, prop.pick or 1))
            if ck is None:
                continue
        t = tier if tier is not None else prop.mesh_tier
        prov = provs.setdefault(t, _mesh_provider(t))
        key = mesh_key(ck, prop, prov)
        if key in seen:
            seen[key].request[2].append(pid)
            continue
        seen[key] = PlannedCall(prov.name, prov.model, f"props.{pid}", prov.estimate(), key, (ck, prop.mesh_tris, [pid], t))
    return list(seen.values())


def run_meshes(recipe: Recipe, only: list[str] | None, dry_run: bool, approve: bool, tier: str | None = None, pin: bool = True) -> list[PlannedCall]:
    calls = plan_meshes(recipe, only, require_concepts=not dry_run, tier=tier)
    todo = [c for c in calls if not cache.has("mesh", c.cache_key)]
    # A download already kept under mesh_raw is only re-normalised, never paid again.
    paid = [c for c in todo if not cache.has("mesh_raw", c.cache_key)]
    total = ledger.check_cap(paid, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"prop meshes: {len(calls)} distinct, {len(todo)} to generate, estimated {total:.2f} USD")
    for c in calls:
        state = "cached" if c not in todo else "renorm" if c not in paid else f"{c.est_usd:.2f} USD"
        print(f"  {c.element:<28} {state:>9}  used by {', '.join(c.request[2])}")
    if dry_run:
        return calls
    for c in todo:
        ck, tris, _, t = c.request
        prov = _mesh_provider(t)
        if not cache.has("mesh_raw", c.cache_key):
            files = prov.image_to_mesh(cache.stage_dir("concept", ck) / "image.png", 0)
            ledger.record(c, recipe.scene_id)
            rd = cache.prepare("mesh_raw", c.cache_key)
            for name, data in files.items():
                (rd / name).write_bytes(data)
            cache.commit("mesh_raw", c.cache_key)
        store_mesh(c.cache_key, tris)
        print(f"  generated {c.element}")
    if pin:
        pin_meshes(recipe, calls)
    return calls


def compare_tiers(recipe: Recipe, only: list[str], tiers: list[str], dry_run: bool, approve: bool) -> Path | None:
    """Generate the same concept on other tiers (not pinned) and lay the versions side by side."""
    from .blender.turntable import render

    runs = {t: run_meshes(recipe, only, dry_run, approve, tier=t, pin=False) for t in tiers}
    if dry_run:
        return None
    lock = cache.read_lock(recipe.scene_id)
    panels = []
    out_dir = scene_dir(recipe.scene_id) / "look"
    for pid in only:
        pinned = lock.get(f"props.{pid}", {}).get("mesh")
        versions = [("pinned (" + (recipe.props[pid].mesh_tier or "default") + ")", pinned)]
        for t, calls in runs.items():
            versions += [(t, c.cache_key) for c in calls if pid in c.request[2]]
        for label, key in versions:
            if not key or not cache.has("mesh", key):
                continue
            png = cache.stage_dir("mesh", key) / "turntable.png"
            if not png.exists():
                render(cache.stage_dir("mesh", key) / "model.glb", png)
            info = json.loads((cache.stage_dir("mesh", key) / "normalize.json").read_text())
            panels.append((f"{pid}: {label}, {info['tris']} tris", Image.open(png)))
    out = contact.sheet(panels, f"{recipe.title}: prop mesh tiers", "same concept and light; only the image-to-3D model differs (5:4:5c)",
                        out_dir / "prop_tiers.jpg", cols=len(tiers) + 1, cell_w=420)
    print(f"comparison sheet: {out}")
    return out


def store_mesh(key: str, tris: int) -> dict:
    """Normalise the paid download (kept apart under `mesh_raw`, so a failure here never pays twice)."""
    from .blender.meshnorm import normalize

    rd = cache.stage_dir("mesh_raw", key)
    src = next((p for ext in (".glb", ".obj") for p in sorted(rd.glob(f"*{ext}"))), None)
    if src is None:
        raise RuntimeError(f"mesh {key[:8]}: no GLB or OBJ among the downloaded files")
    d = cache.prepare("mesh", key)
    info = normalize(src, d / "model.glb", tris)
    (d / "normalize.json").write_text(json.dumps(info, indent=1) + "\n")
    cache.commit("mesh", key)
    return info


def pin_meshes(recipe: Recipe, calls: list[PlannedCall]) -> None:
    lock = cache.read_lock(recipe.scene_id)
    upd = {}
    for c in calls:
        if not cache.has("mesh", c.cache_key):
            continue
        for pid in c.request[2]:
            entry = dict(lock.get(f"props.{pid}", {}))
            entry["mesh"] = c.cache_key
            upd[f"props.{pid}"] = entry
    cache.write_lock(recipe.scene_id, upd)


def generated_glb(recipe: Recipe, pid: str, lock: dict | None = None) -> Path | None:
    """The normalised generated mesh pinned for a prop, if any."""
    lock = cache.read_lock(recipe.scene_id) if lock is None else lock
    k = lock.get(f"props.{pid}", {}).get("mesh")
    if k and cache.has("mesh", k):
        p = cache.stage_dir("mesh", k) / "model.glb"
        return p if p.exists() else None
    return None


def estimate(recipe: Recipe, only: list[str] | None) -> float:
    """Whole-batch dry run: concepts not yet cached plus one mesh per distinct concept."""
    concepts = [c for c, _ in plan_concepts(recipe, only) if not cache.has("concept", c.cache_key)]
    meshes = [c for c in plan_meshes(recipe, only, require_concepts=False) if not cache.has("mesh", c.cache_key)]
    return sum(c.est_usd for c in concepts) + sum(c.est_usd for c in meshes)


PAINTING_PROMPT = (
    "A small framed-style painting, the canvas only filling the whole image edge to edge, no frame, no wall, "
    "no text, no signature: {subject}. Painterly brushwork, warm cozy storybook palette, soft light."
)
PAINTINGS = "environment.dressing.paintings"


def plan_paintings(recipe: Recipe) -> list[PlannedCall]:
    prov = image_provider()
    calls = []
    for i, subject in enumerate(recipe.environment.dressing.paintings):
        req = ImageRequest(
            element=f"{PAINTINGS}.{i}",
            prompt=f"{recipe.style.prop_prefix()} {PAINTING_PROMPT.format(subject=subject)}",
            negative_prompt=", ".join([*recipe.style.negative, "frame", "wall", "text", "lettering", "signature"]),
            seed=recipe.environment.dressing.seed * 100 + i,
            aspect="3x4" if i % 2 == 0 else "4x3",
        )
        tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect}
        key = cache.stage_key("concept", tree, [], prov.name, prov.model, req.seed)
        calls.append(PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req))
    return calls


def run_paintings(recipe: Recipe, dry_run: bool, approve: bool) -> Path | None:
    calls = plan_paintings(recipe)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"paintings: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    if dry_run or not calls:
        return None
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        buf = io.BytesIO()
        Image.open(io.BytesIO(img)).save(buf, "PNG")
        (d / "image.png").write_bytes(buf.getvalue())
        cache.commit("concept", c.cache_key)
        print(f"  generated {c.element}")
    cache.write_lock(recipe.scene_id, {PAINTINGS: {f"concept.{i}": c.cache_key for i, c in enumerate(calls)}})
    panels = [(f"painting {i}", Image.open(cache.stage_dir("concept", c.cache_key) / "image.png")) for i, c in enumerate(calls)]
    out = scene_dir(recipe.scene_id) / "look" / "paintings.jpg"
    return contact.sheet(panels, f"{recipe.title}: gallery paintings", "used as canvas textures by environment.dressing.art", out, cols=5, cell_w=300)


def painting_images(recipe: Recipe) -> list[Path]:
    entry = cache.read_lock(recipe.scene_id).get(PAINTINGS, {})
    out = []
    for i in range(len(recipe.environment.dressing.paintings)):
        k = entry.get(f"concept.{i}")
        if k and cache.has("concept", k):
            out.append(cache.stage_dir("concept", k) / "image.png")
    return out


BACKDROP = "environment.backdrop"
BACKDROP_PROMPT = (
    "A wide panoramic landscape painting seen from inside, edge to edge, no window frame, no interior, no people, "
    "no text: {subject}. The horizon sits a third of the way up the image."
)


def plan_backdrop(recipe: Recipe) -> list[PlannedCall]:
    subject = recipe.environment.backdrop
    if not subject:
        return []
    prov = image_provider()
    req = ImageRequest(
        element=BACKDROP,
        prompt=f"{recipe.style.prop_prefix()} {BACKDROP_PROMPT.format(subject=subject)}",
        negative_prompt=", ".join([*recipe.style.negative, "window", "frame", "interior", "text", "people"]),
        seed=recipe.environment.seed * 100 + 7,
        aspect="3x1",
    )
    tree = {"prompt": req.prompt, "negative": req.negative_prompt, "aspect": req.aspect}
    key = cache.stage_key("concept", tree, [], prov.name, prov.model, req.seed)
    return [PlannedCall(prov.name, prov.model, req.element, prov.estimate(req), key, req)]


def run_backdrop(recipe: Recipe, dry_run: bool, approve: bool) -> Path | None:
    calls = plan_backdrop(recipe)
    todo = [c for c in calls if not cache.has("concept", c.cache_key)]
    total = ledger.check_cap(todo, recipe.budget.per_run_usd, approve, recipe=recipe)
    print(f"backdrop: {len(calls)} planned, {len(todo)} to generate, estimated {total:.2f} USD")
    if dry_run or not calls:
        return None
    prov = image_provider()
    for c in todo:
        img = prov.generate(c.request)
        ledger.record(c, recipe.scene_id)
        d = cache.prepare("concept", c.cache_key)
        buf = io.BytesIO()
        Image.open(io.BytesIO(img)).save(buf, "PNG")
        (d / "image.png").write_bytes(buf.getvalue())
        cache.commit("concept", c.cache_key)
    cache.write_lock(recipe.scene_id, {BACKDROP: {"concept": calls[0].cache_key}})
    out = scene_dir(recipe.scene_id) / "look" / "backdrop.jpg"
    Image.open(cache.stage_dir("concept", calls[0].cache_key) / "image.png").convert("RGB").save(out, quality=88)
    print(f"backdrop: {out}")
    return out


def backdrop_image(recipe: Recipe) -> Path | None:
    k = cache.read_lock(recipe.scene_id).get(BACKDROP, {}).get("concept")
    if recipe.environment.backdrop and k and cache.has("concept", k):
        return cache.stage_dir("concept", k) / "image.png"
    return None
