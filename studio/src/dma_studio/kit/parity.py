"""Implements 13:14:10p, 13:14:10r — the kit parity harness of milestone 11: the Python kit build and its Rust port, case by case.

A build is a folder per case: `kit.json` (or `rejected.txt`, the rejection's reason) and the two baked atlases
(`atlas-right/`, `atlas-left/`: `atlas.json` and its raw cells). `reference` makes the Python build of a folder of
inputs; `compare` checks a candidate build against a reference by the threshold of 13:14:10p and writes
`parity.json` and, per case, a contact sheet (reference, candidate, diff heat map) of every cell that differs.

An input case is a folder holding either a kit's drawings (`rest.png`, `seg.png`, `hold.png`, ...), which are
measured and baked, or `kit.zip`, an already measured kit, which is only baked.

Run: python -m dma_studio.kit.parity synthetic INPUTS          (writes the synthetic cases, (a))
     python -m dma_studio.kit.parity reference INPUTS BUILD    (the Python build of every case)
     python -m dma_studio.kit.parity candidate INPUTS BUILD --measure BIN [--bake]
                                                               (the Rust measuring of the cases with drawings, 13:14:10q;
                                                               with --bake every case's kit baked too, 13:14:10r)
     python -m dma_studio.kit.parity compare REF CAND OUT [--kit-only] [--cases PREFIX,...]
                                                               (exit 1 when any case is outside the threshold)
"""

from __future__ import annotations

import json
import math
import re
import shutil
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

COORD_PX = 2.0  # a kit.json coordinate, in the base drawing's pixels
RATIO = 0.01  # a kit.json number below RATIO_MAX in size is a ratio, not a coordinate
RATIO_MAX = 1.5
PLACE_PX = 1  # a cell's placement in its atlas
PSNR_DB = 40.0
OFF_LEVELS = 16
OFF_SHARE = 0.005
SHEET_ROWS = 24  # most differing images shown on a case's contact sheet
THUMB = 192


# ---- the fixed inputs ----

def synthetic(dest: Path) -> list[str]:
    """(a): synthetic drawing sets, measured and baked by both builds; two are rejected."""
    from PIL import ImageDraw as D

    from .synthetic import BG, H, W, drawing

    def case(name: str, files: dict[str, Image.Image]) -> str:
        d = dest / name
        d.mkdir(parents=True, exist_ok=True)
        for f, im in files.items():
            im.save(d / f"{f}.png")
        return name

    no_band = drawing()
    D.Draw(no_band).rectangle([0, 1200, W, H], fill=BG)
    return [
        case("syn-plain", {"rest": drawing(), "seg": drawing(seg=True, shift=(6, -4)), "hold": drawing(),
                           "sip": drawing(sip=True)}),
        case("syn-braids", {"rest": drawing(braids=True), "seg": drawing(seg=True, braids=True),
                            "hold": drawing(braids=True), "sip": drawing(sip=True, braids=True)}),
        case("syn-no-sip", {"rest": drawing(), "seg": drawing(seg=True), "hold": drawing()}),
        case("syn-shifted", {"rest": drawing(), "seg": drawing(seg=True, shift=(-9, 7)),
                             "hold": drawing(shift=(5, 3)), "sip": drawing(sip=True, shift=(-4, 2))}),
        case("syn-reject-eyes", {"rest": drawing(eyes_white=False), "seg": drawing(seg=True), "hold": drawing()}),
        case("syn-reject-band", {"rest": no_band, "seg": drawing(seg=True), "hold": drawing()}),
    ]


# ---- the Python build ----

def reference_case(src: Path, out: Path, cache: Path, log=print) -> None:
    """The Python build of one case into `out`."""
    from ..film import bake
    from . import build as B
    from . import measure as M

    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as td:
        kit = Path(td) / src.name / "kit"
        if (src / "kit.zip").exists():
            B.unpack(src / "kit.zip", kit)
        else:
            kit.mkdir(parents=True)
            for p in src.glob("*.png"):
                shutil.copy(p, kit / p.name)
            try:
                M.write(kit)
            except M.KitRejected as e:
                (out / "rejected.txt").write_text(str(e) + "\n")
                return
        shutil.copy(kit / "kit.json", out / "kit.json")
        bake.bake_kit(kit, out / "atlas", cache, log)


def reference(inputs: Path, build: Path, log=print) -> list[str]:
    names = sorted(p.name for p in inputs.iterdir() if p.is_dir())
    with tempfile.TemporaryDirectory() as cache:
        for n in names:
            log(f"{n}:")
            reference_case(inputs / n, build / n, Path(cache), log)
    return names


# ---- the Rust build ----

def candidate_case(src: Path, out: Path, measure_bin: str, bake: bool = False) -> str:
    """The Rust build of one case into `out`: its drawings measured (13:14:10q), giving kit.json, rejected.txt or
    error.txt, and with `bake` the measured kit (or the case's `kit.zip`) baked into atlas-right/ and atlas-left/
    (13:14:10r)."""
    import subprocess

    from . import build as B

    if out.exists():
        shutil.rmtree(out)
    out.mkdir(parents=True)
    with tempfile.TemporaryDirectory() as td:
        kit = Path(td) / src.name / "kit"  # as `reference_case` names it: the atlas's name is its last two folders
        if (src / "kit.zip").exists():
            B.unpack(src / "kit.zip", kit)
        else:
            kit.mkdir(parents=True)
            for p in src.glob("*.png"):
                shutil.copy(p, kit / p.name)
            r = subprocess.run([measure_bin, "kit", "measure", str(kit)], capture_output=True, text=True)
            if r.returncode == 2 and r.stdout.startswith("rejected: "):
                (out / "rejected.txt").write_text(r.stdout[len("rejected: "):].strip() + "\n")
                return "rejected"
            if r.returncode != 0:
                (out / "error.txt").write_text(r.stdout + r.stderr)
                return "error"
        shutil.copy(kit / "kit.json", out / "kit.json")
        if not bake:
            return "kit"
        r = subprocess.run([measure_bin, "kit", "bake", str(kit), str(out / "atlas")], capture_output=True, text=True)
        if r.returncode != 0:
            (out / "error.txt").write_text(r.stdout + r.stderr)
            return "error"
        return "baked"


def candidate(inputs: Path, build: Path, measure_bin: str, bake: bool = False, log=print) -> list[str]:
    names = sorted(p.name for p in inputs.iterdir() if p.is_dir() and (bake or not (p / "kit.zip").exists()))
    for n in names:
        log(f"{n}: {candidate_case(inputs / n, build / n, measure_bin, bake)}")
    return names


# ---- the comparison ----

def _numbers(v, path: str = "") -> dict[str, object]:
    """Every leaf of a JSON value by its path; lists keep their length as a leaf too."""
    if isinstance(v, dict):
        out: dict[str, object] = {}
        for k, x in v.items():
            out.update(_numbers(x, f"{path}.{k}" if path else k))
        return out
    if isinstance(v, list):
        out = {f"{path}#len": len(v)}
        for i, x in enumerate(v):
            out.update(_numbers(x, f"{path}[{i}]"))
        return out
    return {path: v}


def _reason(text: str) -> str:
    """A rejection's check: its reason with the measured numbers taken out."""
    return re.sub(r"[-+]?\d+(\.\d+)?%?", "#", text.strip())


def compare_json(ref: dict, cand: dict, place: bool = False) -> tuple[list[str], tuple[str, float, float] | None]:
    """Failures, and the worst number as (path, difference, limit)."""
    a, b = _numbers(ref), _numbers(cand)
    fails = [f"missing {k}" for k in sorted(a.keys() - b.keys())] + [f"extra {k}" for k in sorted(b.keys() - a.keys())]
    worst = None
    for k in sorted(a.keys() & b.keys()):
        x, y = a[k], b[k]
        num = lambda v: isinstance(v, (int, float)) and not isinstance(v, bool)  # noqa: E731
        if num(x) and num(y) and not k.endswith("#len"):
            if place:
                lim = float(PLACE_PX) if k.split(".")[-1] in ("x", "y") else 0.0
            else:
                lim = RATIO if abs(float(x)) < RATIO_MAX else COORD_PX
            d = abs(float(x) - float(y))
            if worst is None or (d / lim if lim else d * 1e9) > (worst[1] / worst[2] if worst[2] else worst[1] * 1e9):
                worst = (k, d, lim)
            if d > lim + 1e-9:
                fails.append(f"{k}: {y} against {x} (limit {lim})")
        elif x != y:
            fails.append(f"{k}: {y!r} against {x!r}")
    return fails, worst


def image_metrics(a: np.ndarray, b: np.ndarray) -> dict:
    """PSNR (dB, inf when equal), the share of pixels off by more than OFF_LEVELS on any channel, the largest error."""
    if a.shape != b.shape:
        return {"shape": [list(a.shape), list(b.shape)], "psnr": 0.0, "off": 1.0, "max": 255}
    d = np.abs(a.astype(np.int16) - b.astype(np.int16))
    mse = float((d.astype(np.float64) ** 2).mean()) if d.size else 0.0
    psnr = math.inf if mse == 0 else 10 * math.log10(255.0 ** 2 / mse)
    per_px = d.max(axis=2) if d.ndim == 3 else d
    off = float((per_px > OFF_LEVELS).mean()) if per_px.size else 0.0
    return {"psnr": psnr, "off": off, "max": int(d.max()) if d.size else 0}


def image_ok(m: dict) -> bool:
    return "shape" not in m and m["psnr"] >= PSNR_DB and m["off"] <= OFF_SHARE


def load_cell(atlas: Path, name: str, meta: dict) -> np.ndarray:
    raw = np.frombuffer((atlas / "cells" / f"{name}.raw").read_bytes(), np.uint8)
    shape = (meta["h"], meta["w"]) if meta["c"] == 1 else (meta["h"], meta["w"], meta["c"])
    return raw.reshape(shape)


def _rgb(a: np.ndarray) -> np.ndarray:
    """A cell as RGB on grey, so alpha and single-channel cells can be looked at."""
    if a.ndim == 2:
        return np.repeat(a[..., None], 3, 2)
    if a.shape[2] == 4:
        al = a[..., 3:4].astype(np.float32) / 255
        return (a[..., :3] * al + 128 * (1 - al)).astype(np.uint8)
    return a[..., :3]


def _thumb(a: np.ndarray) -> Image.Image:
    im = Image.fromarray(_rgb(a))
    im.thumbnail((THUMB, THUMB))
    return im


def _heat(a: np.ndarray, b: np.ndarray) -> Image.Image:
    if a.shape != b.shape:
        return Image.new("RGB", (THUMB, THUMB), (255, 0, 0))
    d = np.abs(a.astype(np.int16) - b.astype(np.int16))
    d = d.max(axis=2) if d.ndim == 3 else d
    v = np.clip(d * 8, 0, 255).astype(np.uint8)
    im = Image.fromarray(np.stack([v, v // 3, 255 - v], 2))
    im.thumbnail((THUMB, THUMB))
    return im


def contact_sheet(rows: list[tuple[str, np.ndarray, np.ndarray, dict]], path: Path) -> None:
    """Reference | candidate | heat map, one row per image, worst first."""
    if not rows:
        return
    h = THUMB + 18
    sheet = Image.new("RGB", (3 * (THUMB + 8) + 8, len(rows) * h + 8), (255, 255, 255))
    d = ImageDraw.Draw(sheet)
    for i, (name, a, b, m) in enumerate(rows):
        y = 8 + i * h
        for j, im in enumerate((_thumb(a), _thumb(b), _heat(a, b))):
            sheet.paste(im, (8 + j * (THUMB + 8), y + 14))
        psnr = "equal" if math.isinf(m["psnr"]) else f"{m['psnr']:.1f} dB"
        d.text((8, y), f"{name}: {psnr}, {m['off'] * 100:.2f}% off, max {m['max']}", fill=(0, 0, 0))
    sheet.save(path)


def compare_case(ref: Path, cand: Path, sheets: Path | None, kit_only: bool = False) -> dict:
    r = {"case": ref.name, "fails": [], "worst_image": None, "worst_number": None}
    if not cand.exists():
        r["fails"].append("no candidate build")
        return r
    if (cand / "error.txt").exists():
        r["fails"].append("candidate failed: " + (cand / "error.txt").read_text()[-400:])
        return r
    rr, cr = ref / "rejected.txt", cand / "rejected.txt"
    if rr.exists() or cr.exists():
        if not (rr.exists() and cr.exists()):
            r["fails"].append("verdict: " + ("rejected" if cr.exists() else "kit") + " against "
                              + ("rejected" if rr.exists() else "kit"))
        elif _reason(rr.read_text()) != _reason(cr.read_text()):
            r["fails"].append(f"rejected for {cr.read_text().strip()!r} against {rr.read_text().strip()!r}")
        return r
    fails, worst = compare_json(json.loads((ref / "kit.json").read_text()), json.loads((cand / "kit.json").read_text()))
    r["fails"] += [f"kit.json {f}" for f in fails]
    worsts = [worst] if worst else []
    rows: list[tuple[str, np.ndarray, np.ndarray, dict]] = []
    for facing in () if kit_only else ("right", "left"):
        ra, ca = ref / f"atlas-{facing}", cand / f"atlas-{facing}"
        if not (ca / "atlas.json").exists():
            r["fails"].append(f"atlas-{facing}: missing")
            continue
        aj, cj = json.loads((ra / "atlas.json").read_text()), json.loads((ca / "atlas.json").read_text())
        ac, cc = aj.pop("cells"), cj.pop("cells")
        if (ref / "kit.json").read_bytes() != (cand / "kit.json").read_bytes():
            aj.pop("key", None), cj.pop("key", None)  # a hash of kit.json's bytes, whose numbers were compared above
        fails, worst = compare_json(aj, cj)
        r["fails"] += [f"atlas-{facing} {f}" for f in fails]
        worsts += [worst] if worst else []
        for n in sorted(ac.keys() - cc.keys()):
            r["fails"].append(f"atlas-{facing} cell {n}: missing")
        for n in sorted(cc.keys() - ac.keys()):
            r["fails"].append(f"atlas-{facing} cell {n}: extra")
        for n in sorted(ac.keys() & cc.keys()):
            fails, worst = compare_json(ac[n], cc[n], place=True)
            r["fails"] += [f"atlas-{facing} cell {n} {f}" for f in fails]
            if worst:
                worsts.append((f"atlas-{facing}.cells.{n}.{worst[0]}", worst[1], worst[2]))
            a, b = load_cell(ra, n, ac[n]), load_cell(ca, n, cc[n])
            m = image_metrics(a, b)
            name = f"{facing}/{n}"
            if not image_ok(m):
                r["fails"].append(f"cell {name}: {m}")
            if r["worst_image"] is None or m["psnr"] < r["worst_image"]["psnr"]:
                r["worst_image"] = {"name": name, **m}
            if m["max"]:
                rows.append((name, a, b, m))
    if worsts:
        k, d, lim = max(worsts, key=lambda w: w[1] / w[2] if w[2] else w[1] * 1e9)
        r["worst_number"] = {"path": k, "diff": d, "limit": lim}
    if sheets is not None:
        rows.sort(key=lambda t: t[3]["psnr"])
        contact_sheet(rows[:SHEET_ROWS], sheets / f"{ref.name}.png")
    return r


def compare(ref: Path, cand: Path, out: Path, kit_only: bool = False, prefixes: tuple[str, ...] = ()) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    names = sorted(p.name for p in ref.iterdir() if p.is_dir() and (not prefixes or p.name.startswith(prefixes)))
    cases = [compare_case(ref / n, cand / n, out, kit_only) for n in names]
    for c in cases:
        c["pass"] = not c["fails"]
        wi = c["worst_image"]
        if wi and math.isinf(wi["psnr"]):
            wi["psnr"] = "equal"
    report = {"threshold": {"coord_px": COORD_PX, "ratio": RATIO, "place_px": PLACE_PX, "psnr_db": PSNR_DB,
                            "off_levels": OFF_LEVELS, "off_share": OFF_SHARE},
              "kit_only": kit_only, "pass": all(c["pass"] for c in cases), "cases": cases}
    (out / "parity.json").write_text(json.dumps(report, indent=1))
    return report


def main(argv: list[str] | None = None) -> int:
    a = sys.argv[1:] if argv is None else argv
    if len(a) == 2 and a[0] == "synthetic":
        print("\n".join(synthetic(Path(a[1]))))
        return 0
    if len(a) == 3 and a[0] == "reference":
        reference(Path(a[1]), Path(a[2]))
        return 0
    if len(a) in (5, 6) and a[0] == "candidate" and a[3] == "--measure" and a[5:] in ([], ["--bake"]):
        candidate(Path(a[1]), Path(a[2]), a[4], bake=a[5:] == ["--bake"])
        return 0
    kit_only = "--kit-only" in a
    a = [v for v in a if v != "--kit-only"]
    prefixes: tuple[str, ...] = ()
    if "--cases" in a:
        i = a.index("--cases")
        prefixes = tuple(a[i + 1].split(","))
        a = a[:i] + a[i + 2:]
    if len(a) == 4 and a[0] == "compare":
        rep = compare(Path(a[1]), Path(a[2]), Path(a[3]), kit_only, prefixes)
        for c in rep["cases"]:
            print(f"{c['case']}: {'pass' if c['pass'] else 'FAIL'}  worst image {c['worst_image']}  "
                  f"worst number {c['worst_number']}")
            for f in c["fails"][:10]:
                print(f"   {f}")
        print("PASS" if rep["pass"] else "FAIL")
        return 0 if rep["pass"] else 1
    print(__doc__, file=sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
