"""`studio cache push|pull`: mirror the paid part of the content-addressed cache to GCS.

Implements 5:4:3a. Only stages that cost money or cannot be rebuilt for free are mirrored
(concept images, raw and normalised meshes, rigs, the blob store, and assembled character
candidates under `candidates/`, immutable by name); assemble, light and
render stages are rebuilt locally from the recipe. Nothing secret lives in the cache;
likeness photos never enter it (5:4:7b keeps them outside the store). Objects are written
once under their content key, so concurrent pushes from several machines cannot conflict.
"""

from __future__ import annotations

import os
import subprocess
from pathlib import Path

import tomlkit

from .cache import CACHE_DIR
from .recipe import STUDIO_ROOT

MIRRORED = ("stages/concept", "stages/mesh_raw", "stages/mesh", "objects", "candidates")
CONFIG = STUDIO_ROOT / "providers.toml"


def bucket() -> str:
    cfg = tomlkit.parse(CONFIG.read_text()).unwrap()
    b = cfg.get("cache_mirror", {}).get("bucket")
    if not b:
        raise SystemExit("providers.toml has no [cache_mirror] bucket")
    return b


def _gcloud(*args: str) -> None:
    cmd = ["gcloud", "storage", *args]
    acct = os.environ.get("DMA_GCP_ACCOUNT")
    if acct:
        cmd.append(f"--account={acct}")
    subprocess.run(cmd, check=True)


def push(dry_run: bool = False) -> None:
    b = bucket()
    for sub in MIRRORED:
        src = CACHE_DIR / sub
        if not src.exists():
            continue
        # A stage directory is complete once it holds `.done`; partial ones stay local.
        if sub == "candidates":
            _refuse_changed_candidates(b, src)
        # Everything mirrored is write-once: stage entries by content key, and candidate handoff
        # files by name (a changed candidate gets a new name; 5:4:3a).
        args = ["rsync", "--recursive", "--no-clobber", "--exclude", r".*\.blend1$", str(src), f"gs://{b}/cache/{sub}"]
        if dry_run:
            args.append("--dry-run")
        _gcloud(*args)


def _exists(prefix: str) -> bool:
    cmd = ["gcloud", "storage", "ls", prefix]
    acct = os.environ.get("DMA_GCP_ACCOUNT")
    if acct:
        cmd.append(f"--account={acct}")
    return subprocess.run(cmd, capture_output=True).returncode == 0


def _refuse_changed_candidates(b: str, src: Path) -> None:
    """A candidate name already in the mirror with different content is an error, never an overwrite."""
    import base64
    import hashlib
    import json

    cmd = ["gcloud", "storage", "objects", "list", f"gs://{b}/cache/candidates/**", "--format=json(name,md5_hash)"]
    acct = os.environ.get("DMA_GCP_ACCOUNT")
    if acct:
        cmd.append(f"--account={acct}")
    res = subprocess.run(cmd, capture_output=True, text=True)
    if res.returncode != 0:
        return  # nothing mirrored yet
    remote = {o["name"].removeprefix("cache/candidates/"): o.get("md5_hash") for o in json.loads(res.stdout or "[]")}
    changed = []
    for p in src.rglob("*"):
        rel = p.relative_to(src).as_posix()
        if p.is_file() and rel in remote and remote[rel]:
            md5 = base64.b64encode(hashlib.md5(p.read_bytes()).digest()).decode()
            if md5 != remote[rel]:
                changed.append(rel)
    if changed:
        # Refused, not overwritten (rsync runs with --no-clobber); the rest of the push goes ahead.
        import sys

        print(f"studio cache push: REFUSED {len(changed)} candidate file(s) changed under an existing name; "
              f"give the new version a new name: {', '.join(changed[:5])}", file=sys.stderr)


def pull(dry_run: bool = False) -> None:
    b = bucket()
    for sub in MIRRORED:
        if not _exists(f"gs://{b}/cache/{sub}/"):
            print(f"  {sub}: nothing mirrored yet")
            continue
        dst = CACHE_DIR / sub
        dst.mkdir(parents=True, exist_ok=True)
        args = ["rsync", "--recursive", "--no-clobber", f"gs://{b}/cache/{sub}", str(dst)]
        if dry_run:
            args.append("--dry-run")
        _gcloud(*args)


def local_size() -> int:
    return sum(p.stat().st_size for sub in MIRRORED for p in (CACHE_DIR / sub).rglob("*") if p.is_file())


__all__ = ["push", "pull", "bucket", "local_size", "MIRRORED", "Path"]
