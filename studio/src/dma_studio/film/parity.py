"""Implements 13:14:8a, 13:14:8b, 13:14:8e, 13:14:8g: the parity check between the Python renderer and `dma-film`.

A is the folder of pictures `render --dump-states` drew, B the folder `dma-film states` drew from the same states
(with its `boxes.jsonl`: each frame's figure box and caption panel). Each frame is measured against the gate of
13:14:8b: mean absolute difference at most 1.0 of 255, 99.9% of pixels within 12, no 4-connected patch of more
than 40 px differing by more than 24, and no difference outside the boxes drawn; the caption panel is held to the
same mean on its own (13:14:8e). A sheet of the worst frames (Python, Rust, difference x8) is written for the by-eye
check.

Run: python -m dma_studio.film.parity A B [--sheet SHEET.jpg] [--json REPORT.json] [--worst N]
     python -m dma_studio.film.parity make SET --work WORK --cast CAST [--only a,b] [--workers N]
     python -m dma_studio.film.parity run SET --work WORK [--binary target/release/dma-film]
`make` draws the fixed set with the Python renderer; `run` bakes what it needs, draws it with `dma-film` and
writes `SET/report.json` and a sheet an item under `SET/sheets/`.
"""

from __future__ import annotations

import argparse
import json
import sys
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage

MEAN, WITHIN, WITHIN_SHARE, PATCH_DIFF, PATCH_PX = 1.0, 12, 0.999, 24, 40


def measure(a: np.ndarray, b: np.ndarray, fig_box=None, cap_box=None) -> dict:
    """The gate on one frame; the caption panel is held to it like the rest (13:14:8e) and its own mean reported.
    Nothing may change outside the boxes `dma-film` drew (the figures' and the panel's)."""
    d = np.abs(a.astype(np.int16) - b.astype(np.int16))
    m = d.max(2)
    lab, n = ndimage.label(m > PATCH_DIFF)
    patch = int(np.bincount(lab.ravel())[1:].max()) if n else 0
    drawn = np.zeros(m.shape, bool)
    for box in (fig_box, cap_box):
        if box:
            x0, y0, x1, y1 = box
            drawn[y0:y1, x0:x1] = True
    outside = int(((m > 0) & ~drawn).sum()) if fig_box else 0
    cap = float(d[cap_box[1]:cap_box[3], cap_box[0]:cap_box[2]].mean()) if cap_box else None
    r = {"mean": float(d.mean()), "within12": float((m <= WITHIN).mean()), "patch": patch, "outside": outside,
         "caption": cap}
    r["ok"] = (r["mean"] <= MEAN and r["within12"] >= WITHIN_SHARE and patch <= PATCH_PX and outside == 0
               and (cap is None or cap <= MEAN))
    return r


def sheet(rows: list[tuple[str, np.ndarray, np.ndarray]], out: Path) -> Path:
    """Python | Rust | difference x8, each at half size, one row a frame."""
    w, h = 640, 360
    im = Image.new("RGB", (w * 3, (h + 24) * len(rows)), (20, 20, 20))
    d = ImageDraw.Draw(im)
    for k, (name, a, b) in enumerate(rows):
        y = k * (h + 24)
        diff = np.clip(np.abs(a.astype(int) - b.astype(int)) * 8, 0, 255).astype(np.uint8)
        for j, pic in enumerate((a, b, diff)):
            im.paste(Image.fromarray(pic).resize((w, h), Image.LANCZOS), (j * w, y + 24))
        d.text((8, y + 4), f"{name}: Python | Rust | difference x8", fill=(230, 230, 230))
    im.save(out, quality=88)
    return out


def compare(a: Path, b: Path, worst: int = 6, sheet_path: Path | None = None) -> dict:
    boxes = {}
    bj = b / "boxes.jsonl"
    if bj.exists():
        for ln in bj.read_text().splitlines():
            if ln.strip():
                v = json.loads(ln)
                boxes[int(v["frame"])] = v
    frames = {}
    for p in sorted(b.glob("*.png")):
        if not (a / p.name).exists():
            continue
        x = np.asarray(Image.open(a / p.name).convert("RGB"))
        y = np.asarray(Image.open(p).convert("RGB"))
        bx = boxes.get(int(p.stem), {})
        frames[p.stem] = measure(x, y, bx.get("figures"), bx.get("caption"))
    if not frames:
        raise SystemExit(f"no frames in both {a} and {b}")
    vals = list(frames.values())
    caps = [v["caption"] for v in vals if v["caption"] is not None]
    report = {
        "frames": len(vals), "failed": sorted(k for k, v in frames.items() if not v["ok"]),
        "mean": {"avg": float(np.mean([v["mean"] for v in vals])), "max": max(v["mean"] for v in vals)},
        "within12": {"min": min(v["within12"] for v in vals)},
        "patch": {"max": max(v["patch"] for v in vals)},
        "outside": {"max": max(v["outside"] for v in vals)},
        "caption": {"max": max(caps)} if caps else None,
        "per_frame": frames,
    }
    if sheet_path:
        names = sorted(frames, key=lambda k: -frames[k]["mean"])[:worst]
        sheet([(n, np.asarray(Image.open(a / f"{n}.png").convert("RGB")), np.asarray(Image.open(b / f"{n}.png").convert("RGB")))
               for n in names], sheet_path)
    return report


# ---------------------------------------------------------------- the fixed set (13:14:8a)

STRETCH = 300  # frames of each sample date


def _sample_job(job: dict) -> str:
    from ..date import render as R
    from ..date.prep import prep_captioned

    d, work, states = Path(job["dir"]), Path(job["work"]), Path(job["states"])
    prep_captioned(d, log=lambda m: None)
    cast = R.load_cast(d)
    tl = R.build(d, sippers=R.can_sip(work, cast), raisers=R.can_raise(cast))
    # the stretch starts a little before the first pose change, so it holds a swap, a sip or a raise
    first = min((t for tr in tl.tracks.values() for t, _ in tr.sched[1:]), default=3.0)
    a = max(0, int((first - 3.0) * R.FPS))
    R.dump_states(d, work, states, (a, a + STRETCH))
    return str(states)


def _still_job(job: dict) -> str:
    from ..date import matrix as Mx
    from ..date import render as R

    work, states = Path(job["work"]), Path(job["states"])
    tl = Mx.timeline(job["scene"], job["cast"], job["pose"], "ada")
    pics = states.with_name(states.name + ".frames")
    pics.mkdir(parents=True, exist_ok=True)
    rec: dict = {"frame": 30, "t": 1.0}
    R.frame(1.0, Mx._assets(work, job["cast"], job["scene"]), tl, rec).save(pics / "000030.png")
    states.write_text(json.dumps({"scene": job["scene"], "captions": False, "cast": job["cast"]}) + "\n"
                      + json.dumps(rec) + "\n")
    return str(states)


def make(out: Path, work: Path, cast: Path, only: list[str] | None = None, workers: int = 4) -> Path:
    """The fixed, seeded parity set from the bucket's art: 300 consecutive frames of each sample date (13:7:2f,
    drawn captioned so no speech is bought; the frames' states cover the same poses, lids and mouths) and one
    launch-matrix still for every default character in each seat, the scenes and poses taken in turn (13:3:3a).
    `cast` is laid out `{id}/{scheme}/kit.json` (unpacked kits). Writes `manifest.json`: per item its states file,
    scene and the two seats' kits."""
    import multiprocessing as mp

    from ..date import matrix as Mx
    from ..date import samples as Sm
    from ..kit import load as KL

    out.mkdir(parents=True, exist_ok=True)
    items, sjobs, tjobs = [], [], []
    for src in Sm.transcripts(only):
        t = json.loads(src.read_text())
        d = out / "dates" / src.stem
        d.mkdir(parents=True, exist_ok=True)
        (d / "transcript.json").write_text(json.dumps(t, indent=1, ensure_ascii=False))
        kits = {slot: str((cast / Sm.spec(c)).resolve()) for slot, c in zip(t["personas"], t["characters"])}
        (d / "cast.json").write_text(json.dumps(kits))
        states = out / "states" / f"{src.stem}.jsonl"
        states.parent.mkdir(exist_ok=True)
        sjobs.append({"dir": str(d), "work": str(work), "states": str(states)})
        items.append({"name": src.stem, "states": str(states), "scene": t.get("setting"), "cast": kits})
    chars = sorted(p.parent.parent.name for p in cast.glob("*/original/kit.json"))
    if only:
        chars = [c for c in chars if c in only]
    scenes = [sc.slug for sc in Mx.ready_scenes(work)]
    for k, c in enumerate(chars):
        partner = chars[(k + 1) % len(chars)]
        kits = {"ada": str((cast / c / "original").resolve()), "bram": str((cast / partner / "original").resolve())}
        has = json.loads((cast / c / "original" / "kit.json").read_text())["poses"]
        poses = [p for p in Mx.POSES if p in has and (p != "sip" or KL.can_sip(cast / c / "original"))]
        scene, pose = scenes[k % len(scenes)], poses[k % len(poses)]
        states = out / "states" / f"still-{c}.jsonl"
        tjobs.append({"work": str(work), "states": str(states), "scene": scene, "cast": kits, "pose": pose})
        items.append({"name": f"still-{c}", "states": str(states), "scene": scene, "cast": kits})
    with mp.get_context("spawn").Pool(workers) as pool:
        for s in pool.imap_unordered(_still_job, tjobs):
            print(f"  {s}", flush=True)
        for s in pool.imap_unordered(_sample_job, sjobs):
            print(f"  {s}", flush=True)
    for it in items:  # the scene the renderer actually drew (13:7:3c)
        it["scene"] = json.loads(Path(it["states"]).read_text().splitlines()[0])["scene"]
    (out / "manifest.json").write_text(json.dumps(items, indent=1))
    return out / "manifest.json"


def atlas_for(kit: str, slot: str, work: Path, atlases: Path) -> Path:
    """The packed atlas of `kit` (a kit folder, or a built-in rig's name) in `slot`, baked once into `atlases`."""
    from . import bake as B

    facing = "right" if slot == "ada" else "left"
    k = Path(kit)
    name = f"{k.parent.name}-{k.name}" if k.exists() else kit
    z = atlases / f"{name}-{facing}.tar.zst"
    if not z.exists():
        if k.exists():
            for m in B.bake_kit(k, atlases / name, work / ".kit_cache", log=lambda s: None):
                d = atlases / f"{name}-{m['facing']}"
                B.pack(d)
                import shutil

                shutil.rmtree(d)
        else:
            d = atlases / f"{name}-{facing}"
            B.bake_builtin(kit, work, d, log=lambda s: None)
            B.pack(d)
    return z


def run(out: Path, work: Path, binary: Path, worst: int = 6) -> int:
    """Bakes the atlases and scene packs the set needs, draws every item with `dma-film states` and checks it."""
    import shutil
    import subprocess

    from . import bake as B

    items = json.loads((out / "manifest.json").read_text())
    atlases = out / "atlases"
    atlases.mkdir(exist_ok=True)
    failed, reports = 0, {}
    for it in items:
        sc = atlases / f"scene-{it['scene']}.tar.zst"
        if not sc.exists():
            B.bake_scene(it["scene"], work, atlases / f"scene-{it['scene']}", log=lambda s: None)
            B.pack(atlases / f"scene-{it['scene']}")
            shutil.rmtree(atlases / f"scene-{it['scene']}")
        cast = it.get("cast") or {}
        left = atlas_for(cast.get("ada", "ada"), "ada", work, atlases)
        right = atlas_for(cast.get("bram", "bram"), "bram", work, atlases)
        drawn = out / "rust" / it["name"]
        subprocess.run([str(binary), "states", it["states"], "--scene", str(sc), "--left", str(left), "--right",
                        str(right), "--out", str(drawn)], check=True, stderr=subprocess.DEVNULL)
        (out / "sheets").mkdir(exist_ok=True)
        r = compare(Path(it["states"] + ".frames"), drawn, worst, out / "sheets" / f"{it['name']}.jpg")
        r.pop("per_frame")
        reports[it["name"]] = r
        failed += len(r["failed"])
        print(f"  {it['name']}: {r['frames']} frames, mean max {r['mean']['max']:.3f}, within 12 min "
              f"{r['within12']['min'] * 100:.3f}%, patch max {r['patch']['max']}, outside {r['outside']['max']}"
              + (f", caption {r['caption']['max']:.2f}" if r["caption"] else "") + f", {len(r['failed'])} failed",
              flush=True)
    (out / "report.json").write_text(json.dumps(reports, indent=1))
    return failed


def main(argv: list[str] | None = None) -> int:
    argv = list(sys.argv[1:] if argv is None else argv)
    if argv and argv[0] in ("make", "run"):
        ap = argparse.ArgumentParser(prog=f"dma_studio.film.parity {argv[0]}")
        ap.add_argument("out", type=Path)
        ap.add_argument("--work", type=Path, required=True)
        ap.add_argument("--cast", type=Path, help="unpacked default cast, {id}/{scheme}/kit.json (make)")
        ap.add_argument("--only", default="")
        ap.add_argument("--workers", type=int, default=4)
        ap.add_argument("--binary", type=Path, default=Path("target/release/dma-film"))
        a = ap.parse_args(argv[1:])
        if argv[0] == "make":
            print(make(a.out, a.work, a.cast, [s for s in a.only.split(",") if s] or None, a.workers))
            return 0
        n = run(a.out, a.work, a.binary)
        print(f"{n} frames failed the gate")
        return 1 if n else 0
    ap = argparse.ArgumentParser(prog="dma_studio.film.parity", description="Python vs dma-film frames (13:14:8b)")
    ap.add_argument("a", type=Path, help="the Python renderer's pictures")
    ap.add_argument("b", type=Path, help="dma-film's pictures (with boxes.jsonl)")
    ap.add_argument("--sheet", type=Path)
    ap.add_argument("--json", type=Path)
    ap.add_argument("--worst", type=int, default=6)
    a = ap.parse_args(argv)
    r = compare(a.a, a.b, a.worst, a.sheet)
    if a.json:
        a.json.write_text(json.dumps(r, indent=1))
    print(f"{r['frames']} frames: mean diff avg {r['mean']['avg']:.3f} max {r['mean']['max']:.3f} of 255; "
          f"within 12 min {r['within12']['min'] * 100:.3f}%; largest patch over 24: {r['patch']['max']} px; "
          f"pixels changed outside the figures' box: {r['outside']['max']}"
          + (f"; caption panel mean max {r['caption']['max']:.2f}" if r["caption"] else "")
          + f"; {len(r['failed'])} failed")
    return 1 if r["failed"] else 0


if __name__ == "__main__":
    sys.exit(main())
