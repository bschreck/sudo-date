"""Implements 13:7:2f: the landing page reel's voiced sample dates between default-cast characters.

Every transcript in `studio/dates/samples/*.json` (the 5:4:21b format the worker writes: `setting`, `personas`
["ada", "bram"], `names`, `turns`, `voices` per slot, plus `characters`, one default-cast `id` or `id/scheme` per
slot, 13:3:2e) is made into `OUT/<slug>/` the way the render worker makes a voiced date (13:6:1b): the two kits
drawn in its `cast.json`, voiced prep through Text to Dialogue (5:4:21c, 5:4:21i, every paid call ledgered),
the render (5:4:21e) and the reel's web files (13:7:2d). With `--clean` only `date.mp4`, `web.mp4`,
`poster.jpg`, `captions.vtt` and `transcript.json` are kept.

Run: python -m dma_studio.date.samples OUT --work WORK --cast CAST_DIR [--only slug,slug] [--workers N]
     [--a2f-root STUDIO_DIR] [--clean] [--dry]
CAST_DIR is laid out like the bucket's `default_cast/` (`{id}/{scheme}/kit.zip`); a gs:// prefix is mirrored.
"""

from __future__ import annotations

import json
import shutil
import sys
from pathlib import Path

from ..recipe import STUDIO_ROOT

SAMPLES = STUDIO_ROOT / "dates" / "samples"
KEEP = {"date.mp4", "web.mp4", "poster.jpg", "captions.vtt", "transcript.json"}


def transcripts(only: list[str] | None = None) -> list[Path]:
    return [p for p in sorted(SAMPLES.glob("*.json")) if not only or p.stem in only]


def spec(c: str) -> str:
    return c if "/" in c else f"{c}/original"


def estimate(t: dict) -> tuple[int, float]:
    """(characters sent to ElevenLabs, estimated USD) for a transcript, at `providers.toml`'s rate."""
    from ..providers.elevenlabs import config
    from .prep import voiced

    chars = sum(len(voiced(turn)) for turn in t["turns"])
    return chars, round(chars * config()["usd_per_1k_chars"] / 1000, 4)


def make(src: Path, out: Path, work: Path, cast: Path, workers: int, log=print) -> Path:
    from .matrix import kit_dir
    from .prep import load_personas, prep
    from .reel import web_files
    from .render import render

    t = json.loads(src.read_text())
    d = out / src.stem
    d.mkdir(parents=True, exist_ok=True)
    (d / "transcript.json").write_text(json.dumps(t, indent=1, ensure_ascii=False))
    kits = {slot: str(kit_dir(cast, spec(c), out / "_kits")[0].resolve())
            for slot, c in zip(t["personas"], t["characters"])}
    (d / "cast.json").write_text(json.dumps(kits))
    if not (d / "date.mp4").exists():
        prep(d, load_personas(t), log=log, cap_usd=2.0)
        render(d, work, workers=workers, log=log)
    web_files(d)
    return d


def clean(d: Path) -> None:
    for p in d.iterdir():
        if p.name not in KEEP:
            shutil.rmtree(p) if p.is_dir() else p.unlink()


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio date samples", description="the reel's voiced sample dates (13:7:2f)")
    ap.add_argument("out", type=Path)
    ap.add_argument("--work", type=Path, required=True, help="the renderer's art folder (5:4:21e)")
    ap.add_argument("--cast", required=True, help="default cast folder or gs:// prefix (13:3:2e)")
    ap.add_argument("--only", default="", help="comma-separated slugs")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--a2f-root", type=Path, help="studio folder whose .cache/downloads holds the Audio2Face weights")
    ap.add_argument("--clean", action="store_true", help="keep only the reel's files in each date folder")
    ap.add_argument("--dry", action="store_true", help="only print the ElevenLabs estimate")
    a = ap.parse_args(argv)
    only = [s for s in a.only.split(",") if s] or None
    srcs = transcripts(only)
    total = 0.0
    for p in srcs:
        n, usd = estimate(json.loads(p.read_text()))
        total += usd
        print(f"{p.stem}: {n} characters, about {usd:.2f} USD")
    print(f"total about {total:.2f} USD for {len(srcs)} dates")
    if a.dry:
        return 0
    if a.a2f_root:
        from ..perform import speech

        speech.STUDIO_ROOT = a.a2f_root.resolve()  # model_dir() reads the weights' folder relative to it
    from .matrix import mirror_cast

    cast = mirror_cast(a.cast, a.out / "_cast")
    for p in srcs:
        print(f"== {p.stem}", flush=True)
        d = make(p, a.out, a.work, cast, a.workers)
        if a.clean:
            clean(d)
    return 0


if __name__ == "__main__":
    sys.exit(main())
