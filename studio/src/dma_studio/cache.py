"""Stage cache keys, content-addressed store, and scene.lock.

Implements 5:4:3, 5:4:3a, 5:4:3c, 5:4:15e (the speech stage), 5:4:15o (the capture stage), 5:4:7j (candidate content hashes), 5:4:7d (candidate variants never key the scene).
"""

from __future__ import annotations

import contextlib
import fcntl
import hashlib
import shutil
from pathlib import Path
from typing import Any

import tomlkit

from .recipe import STUDIO_ROOT, Recipe, canonical, load_lighting, scene_dir

CACHE_DIR = STUDIO_ROOT / ".cache"

# Bump a stage's version whenever its code changes what it produces.
STAGE_VERSIONS = {
    "concept": 1,
    "mesh": 1,
    "assemble": 12,
    "light": 2,
    "render": 1,
    "perform": 1,
    "playblast": 1,
    "mux": 1,
    "speech": 1,
    "facecal": 1,
    "capture": 1,  # 5:4:15o
}

PLACEHOLDER = ("kit", "greybox-v1")
# Pinned paid meshes the last scene_keys call could not find in the local cache.
MISSING: list[str] = []


def stage_key(
    stage: str,
    subtree: Any,
    upstream: list[str] | tuple[str, ...] = (),
    provider: str = "",
    model: str = "",
    seed: int | None = None,
) -> str:
    """SHA-256 of exactly the inputs that affect a stage's result (5:4:3a)."""
    if stage not in STAGE_VERSIONS:
        raise ValueError(f"unknown stage {stage}")
    payload = {
        "stage": stage,
        "version": STAGE_VERSIONS[stage],
        "subtree": subtree,
        "upstream": list(upstream),
        "provider": provider,
        "model": model,
        "seed": seed,
    }
    return hashlib.sha256(canonical(payload).encode()).hexdigest()


# Fields of a placed element that are placement (tier T0) rather than shape.
_PLACEMENT = {"position", "rotation_deg", "scale", "tags", "affordance", "locked", "variants", "pick"}
# Fields that steer generation but not the grey-box placeholder shape.
_GENERATION_ONLY = {"prompt", "description", "outfit", "hair", "reference", "reference_box", "seed", "candidate", "rig_donor", "candidates"}


def _shape(d: dict[str, Any]) -> dict[str, Any]:
    return {k: v for k, v in d.items() if k not in _PLACEMENT | _GENERATION_ONLY}


def scene_keys(recipe: Recipe, lock: dict[str, dict[str, str]] | None = None) -> dict[str, dict[str, str]]:
    """All stage keys for a recipe, by element path.

    A generated concept or mesh pinned in scene.lock (5:4:3b) is used as is; otherwise
    the concept key is the planned one, and the grey-box placeholder mesh key depends
    only on the element's shape fields, never on its concept (a placeholder ignores
    the concept image, so a prompt or style edit must not rebuild the grey-box).
    """
    data = recipe.model_dump(mode="json")
    style = data["style"]
    lock = read_lock(recipe.scene_id) if lock is None else lock
    keys: dict[str, dict[str, str]] = {}
    mesh_keys: list[str] = []
    missing: list[str] = []

    for kind, table in (("props", data["props"]), ("characters", data["characters"])):
        for eid, el in sorted(table.items()):
            path = f"{kind}.{eid}"
            pinned = lock.get(path, {})
            prompt_tree = {"style": style, "prompt": el.get("prompt") or el.get("description")}
            concept = stage_key("concept", prompt_tree, provider="planned", model="", seed=el["seed"])
            if pinned.get("concept") and has("concept", pinned["concept"]):
                concept = pinned["concept"]
            placeholder = stage_key("mesh", {"kind": kind, **_shape(el)}, (), *PLACEHOLDER, seed=el["seed"])
            if pinned.get("mesh") and has("mesh", pinned["mesh"]):
                mesh = pinned["mesh"]
            else:
                if pinned.get("mesh") and pinned["mesh"] != placeholder and not el.get("candidate"):
                    missing.append(f"{path} mesh {pinned['mesh'][:12]}")
                mesh = placeholder
            keys[path] = {"concept": concept, "mesh": mesh}
            mesh_keys.append(mesh)

    env = data["environment"]
    shell = stage_key("mesh", env, provider=PLACEHOLDER[0], model=PLACEHOLDER[1], seed=env["seed"])
    keys["environment"] = {"mesh": shell}

    # Everything about a placed element except what only feeds its generation (prompt, variants, pick).
    placement = {
        f"{k}.{eid}": {f: v for f, v in el.items() if f not in _NOT_ASSEMBLED}
        for k in ("props", "characters")
        for eid, el in sorted(data[k].items())
    }
    # A cast look-dev candidate replaces the pinned mesh (5:4:7j): the assembly follows the bytes of the
    # candidate file (and its rig donor), never only its name, and no longer depends on the unused mesh.
    for cid, el in sorted(data["characters"].items()):
        if not el.get("candidate"):
            continue
        mesh_keys.remove(keys[f"characters.{cid}"]["mesh"])
        for field in ("candidate", "rig_donor"):
            if el.get(field):
                digest = candidate_sha256(el[field])
                if digest is None:
                    missing.append(f"characters.{cid}.{field} {el[field]}")
                placement[f"characters.{cid}"][f"{field}_sha256"] = digest
    MISSING[:] = missing
    if missing:
        # A pinned paid mesh absent from this machine's cache silently becomes a grey-box placeholder
        # and changes every downstream key; say so (run `studio cache pull`).
        import sys

        print(f"studio: {len(missing)} pinned mesh(es) or candidate(s) missing from the local cache "
              f"(run `studio cache pull`): {', '.join(missing[:5])}", file=sys.stderr)
    placement["environment.dressing"] = env.get("dressing")
    # Generated images the assembly paints onto surfaces (gallery paintings, the window backdrop).
    placement["images"] = {k: lock.get(k) for k in ("environment.dressing.paintings", "environment.backdrop")}
    assemble = stage_key("assemble", {"placement": placement, "code": _code_hash("kit.py", "dressing.py", "prims.py", "cast.py")}, [shell, *mesh_keys])
    light = stage_key("light", {"lighting": load_lighting(recipe), "code": _code_hash("stage.py", "eevee.py")}, [assemble])
    keys["scene"] = {"assemble": assemble, "light": light}

    for cid, cam in sorted(data["cameras"].items()):
        keys[f"cameras.{cid}"] = {
            "render.preview": stage_key("render", {"camera": cam, "render": data["render"], "quality": "preview"}, [light]),
            "render.final": stage_key("render", {"camera": cam, "render": data["render"], "quality": "final"}, [light]),
        }
    return keys


def read_lock(scene: str) -> dict[str, dict[str, str]]:
    p = scene_dir(scene) / "scene.lock"
    return tomlkit.parse(p.read_text()).unwrap() if p.exists() else {}


def write_lock(
    scene: str, keys: dict[str, dict[str, str]], path: Path | None = None, unpin: tuple[str, ...] = ()
) -> Path:
    """Write scene.lock; generated look options (`look.*`) stay pinned across writes (5:4:3b)."""
    old = {k: v for k, v in read_lock(scene).items() if k not in unpin}
    # Merge per element and stage, so keys pinned by paid stages survive partial writes.
    keys = {**old, **{el: {**old.get(el, {}), **st} for el, st in keys.items()}}
    # A writer that started before a paid stage finished must not drop its pin: an
    # uncached key never replaces a cached concept or mesh (only unpin does).
    for el, st in keys.items():
        for stage in ("concept", "mesh"):
            prev = old.get(el, {}).get(stage)
            if prev and st.get(stage) != prev and has(stage, prev) and not has(stage, st[stage]):
                st[stage] = prev
    doc = tomlkit.document()
    doc.add(tomlkit.comment("Generated by `studio`; maps each element to its stage cache keys (Bible 5:4:3a)."))
    for el in sorted(keys):
        t = tomlkit.table()
        for stage, k in sorted(keys[el].items()):
            t[stage] = k
        doc[el] = t
    out = path or scene_dir(scene) / "scene.lock"
    out.write_text(tomlkit.dumps(doc))
    return out


# Fields that only steer generation; everything else about a placed element feeds the assembly.
# Candidate variants (5:4:7d) only build look-dev candidates; a cast one enters through its file's bytes.
_NOT_ASSEMBLED = {"prompt", "description", "outfit", "hair", "variants", "pick", "locked", "reference", "reference_box", "isolate_mask", "mesh_source", "mesh_polycount", "candidates"}


BLENDER_SRC = Path(__file__).parent / "blender"


def _code_hash(*names: str) -> str:
    """Hash of the tracked Blender builder sources (content only: never paths, mtimes, or bytecode),
    so a change to how scenes are built invalidates cached stages on every machine alike."""
    h = hashlib.sha256()
    for n in names:
        h.update(n.encode() + b"\0" + (BLENDER_SRC / n).read_bytes().replace(b"\r\n", b"\n"))
    return h.hexdigest()[:16]


def candidate_path(name: str) -> Path:
    """A look-dev candidate `<line>/<name>` (5:4:7d), e.g. ada_B/B_parts4 -> .cache/candidates/ada_B/B_parts4.blend."""
    return CACHE_DIR / "candidates" / f"{name}.blend"


_DIGESTS: dict[tuple[str, int, int], str] = {}


def candidate_sha256(name: str) -> str | None:
    """SHA-256 of a candidate file's bytes, or None when it is not in the local cache (5:4:7j).
    Memoised per process by path, size and mtime; the key itself depends only on content."""
    p = candidate_path(name)
    try:
        st = p.stat()
    except FileNotFoundError:
        return None
    memo = (str(p), st.st_size, st.st_mtime_ns)
    if memo not in _DIGESTS:
        h = hashlib.sha256()
        with p.open("rb") as f:
            for chunk in iter(lambda: f.read(1 << 22), b""):
                h.update(chunk)
        _DIGESTS[memo] = h.hexdigest()
    return _DIGESTS[memo]


def stage_dir(stage: str, key: str) -> Path:
    return CACHE_DIR / "stages" / stage / key[:2] / key


def has(stage: str, key: str) -> bool:
    return (stage_dir(stage, key) / ".done").exists()


def commit(stage: str, key: str) -> None:
    (stage_dir(stage, key) / ".done").write_text("")


def prepare(stage: str, key: str) -> Path:
    d = stage_dir(stage, key)
    if d.exists() and not has(stage, key):
        shutil.rmtree(d)
    d.mkdir(parents=True, exist_ok=True)
    return d


def put_blob(data: bytes, suffix: str = "") -> Path:
    h = hashlib.sha256(data).hexdigest()
    p = CACHE_DIR / "objects" / h[:2] / f"{h}{suffix}"
    if not p.exists():
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
    return p


@contextlib.contextmanager
def gpu_lock():
    """One Cycles render at a time on this machine (two at once trip the Metal GPU watchdog; 5:4:8a)."""
    CACHE_DIR.mkdir(parents=True, exist_ok=True)
    with (CACHE_DIR / "gpu.lock").open("w") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        try:
            yield
        finally:
            fcntl.flock(f, fcntl.LOCK_UN)
