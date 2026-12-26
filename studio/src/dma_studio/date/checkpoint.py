"""Implements 13:4:2c: a render's finished work is kept in the bucket so a retry resumes instead of starting over.

Under `dates/<date_id>/render/` (beside the date's video, so erasure and the server's clean-up take it with the
date, 13:6:4): `prep-<key>.tar`, a voiced date's prepared lines (speech audio, face curves, timing) and the
dialogue responses they were cut from (5:4:21i), kept even when preparing fails part way, so a retry does not pay
for the speech again; and `seg-<key>/<first frame>.mp4`, each finished chunk of frames. Each key
hashes everything the stored work was made from, so a changed transcript, voice, kit or renderer never reuses
stale work. Without a bucket (a worker on the MacBook Pro) nothing is kept and a retry starts again.
"""

from __future__ import annotations

import hashlib
import io
import json
import os
import tarfile
from pathlib import Path

from .. import cloud

# Bump when a change to the renderer changes its pixels, so no chunk drawn by the old code is joined to new ones.
RENDER_VERSION = "2026-12-09c"  # c: mouths from the audio (5:4:21j) and figures that bend instead of sliding (5:4:21k)


def digest(*parts) -> str:
    return hashlib.sha256(json.dumps(parts, sort_keys=True, default=str).encode()).hexdigest()[:16]


class Checkpoint:
    def __init__(self, bucket: str | None, date_id: str, log=print):
        self.bucket, self.prefix, self.log = bucket, f"dates/{date_id}/render/", log
        self._names: set[str] | None = None

    @classmethod
    def from_env(cls, date_id: str, log=print) -> "Checkpoint":
        return cls(os.environ.get("DMA_GCS_BUCKET") or None, date_id, log)

    def _have(self) -> set[str]:
        if self._names is None:
            try:
                self._names = set(cloud.names(self.bucket, self.prefix)) if self.bucket else set()
            except Exception as e:  # a checkpoint is an optimisation: never fail the render over it
                self.log(f"  checkpoints unavailable ({type(e).__name__}); rendering from the start")
                self._names = set()
        return self._names

    def _put(self, name: str, src: Path) -> None:
        if not self.bucket:
            return
        try:
            cloud.put(self.bucket, self.prefix + name, src)
            self._have().add(self.prefix + name)
        except Exception as e:
            self.log(f"  could not keep {name} ({type(e).__name__}); a retry would redo it")

    # ------------------------------------------------------------ prepared lines

    def restore_prep(self, key: str, date_dir: Path) -> bool:
        """Unpacks the prepared lines into `date_dir/lines`; True when they were there."""
        name = self.prefix + f"prep-{key}.tar"
        if name not in self._have():
            return False
        tmp = date_dir / f"prep-{key}.tar"
        try:
            if not cloud.get(self.bucket, name, tmp):
                return False
            unpack_lines(tmp.read_bytes(), date_dir)
            return True
        except Exception as e:
            self.log(f"  could not restore the prepared lines ({type(e).__name__}); preparing again")
            return False
        finally:
            tmp.unlink(missing_ok=True)

    def save_prep(self, key: str, date_dir: Path) -> None:
        if not self.bucket:
            return
        tmp = date_dir / f"prep-{key}.tar"
        tmp.write_bytes(pack_lines(date_dir))
        self._put(f"prep-{key}.tar", tmp)
        tmp.unlink(missing_ok=True)

    # ------------------------------------------------------------ frame chunks

    def has_segment(self, key: str, first: int) -> bool:
        return self.prefix + f"seg-{key}/{first:06d}.mp4" in self._have()

    def restore_segment(self, key: str, first: int, dest: Path) -> bool:
        try:
            return cloud.get(self.bucket, self.prefix + f"seg-{key}/{first:06d}.mp4", dest)
        except Exception:
            return False

    def save_segment(self, key: str, first: int, src: Path) -> None:
        self._put(f"seg-{key}/{first:06d}.mp4", src)


def pack_lines(date_dir: Path) -> bytes:
    """`lines/` as a tar, each line's face curves (kept in the studio's cache) carried in as `NN.curves.json`."""
    buf = io.BytesIO()
    ld = date_dir / "lines"
    with tarfile.open(fileobj=buf, mode="w") as tf:
        for p in sorted(ld.iterdir()):
            if p.stem.startswith("dlg-") and p.suffix == ".json":  # a dialogue response, paid for (5:4:21i)
                tf.add(p, arcname=p.name)
                continue
            if not p.stem.isdigit() or p.suffix not in (".json", ".wav"):
                continue
            if p.suffix == ".json":
                meta = json.loads(p.read_text())
                if meta.get("curves"):
                    tf.add(meta["curves"], arcname=f"{p.stem}.curves.json")
            tf.add(p, arcname=p.name)
    return buf.getvalue()


def unpack_lines(data: bytes, date_dir: Path) -> None:
    ld = date_dir / "lines"
    ld.mkdir(parents=True, exist_ok=True)
    with tarfile.open(fileobj=io.BytesIO(data)) as tf:
        for m in tf.getmembers():
            if not m.isfile() or "/" in m.name or m.name.startswith("."):
                continue  # only plain files of our own naming
            (ld / m.name).write_bytes(tf.extractfile(m).read())
    for p in ld.glob("[0-9]*.json"):
        if not p.stem.isdigit():
            continue
        meta = json.loads(p.read_text())
        c = ld / f"{p.stem}.curves.json"
        if meta.get("curves") and c.exists():
            meta["curves"] = str(c.resolve())
            p.write_text(json.dumps(meta, indent=1))
