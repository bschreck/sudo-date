"""Implements 5:4:21f, 5:4:23a: `python -m dma_studio.date run OUT --work WORK` (converse, prep, render), or one step:
`converse OUT`, `prep OUT`, `render OUT --work WORK`."""

from __future__ import annotations

import sys


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if not argv or argv[0] not in ("run", "converse", "prep", "render"):
        print(__doc__)
        return 2
    cmd, rest = argv[0], argv[1:]
    if cmd == "converse":
        from .converse import main as m
        return m(rest)
    if cmd == "prep":
        from .prep import main as m
        return m(rest)
    if cmd == "render":
        from .render import main as m
        return m(rest)
    import argparse
    from pathlib import Path

    ap = argparse.ArgumentParser(prog="studio date run")
    ap.add_argument("out", type=Path)
    ap.add_argument("--work", type=Path, required=True)
    ap.add_argument("--max-seconds", type=float, default=300.0)
    ap.add_argument("--backend", default="auto")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--scene", default="castle-library-cafe", help="a built-in scene (5:4:23a)")
    a = ap.parse_args(rest)
    from .converse import main as conv
    from .prep import main as prep
    from .render import main as rend

    if not (a.out / "transcript.json").exists():
        conv([str(a.out), "--max-seconds", str(a.max_seconds), "--backend", a.backend, "--scene", a.scene])
    prep([str(a.out)])
    return rend([str(a.out), "--work", str(a.work), "--workers", str(a.workers)])


if __name__ == "__main__":
    sys.exit(main())
