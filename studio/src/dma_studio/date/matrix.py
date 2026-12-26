"""Implements 13:3:3a: the launch-gate matrix of the default cast in every ready scene.

For every published default character (`default_cast/catalog.json`, 13:3:2e) and every ready scene (5:4:23: in the
render catalog with its plate in WORK) one still is drawn with the date renderer (`render.frame`), the character
seated on the left in its default scheme, talking, opposite a fixed partner on the right; each scene gets a contact
sheet of its cells. Two more sheets: every character in every scheme, seated on the right opposite the partner in
the café (`schemes.jpg`), and every character's poses (rest, raise, hold, sip) in the café (`poses.jpg`).

The cast is mirrored from object storage with `gcloud storage rsync` (or read from a local folder laid out the same
way); kits are unpacked once per content hash. A cell is redrawn only when its key changes: the kit's and partner's
md5, the plate's, and the renderer's source. No paid call is made.

Run: python -m dma_studio.date.matrix OUT --work WORK [--cast gs://BUCKET/default_cast | DIR] [--partner ID/SCHEME]
     [--only id,id] [--scenes slug,slug] [--workers N]
"""

from __future__ import annotations

import argparse
import hashlib
import json
import multiprocessing as mp
import os
import subprocess
from pathlib import Path

from PIL import Image, ImageDraw

from . import render as R
from . import scenes as S

CAST = "gs://YOUR-GCS-BUCKET/default_cast"  # the bucket your deploy uploads the default cast to
PARTNER = "bot-pearl/original"
POSES = ("rest", "raise", "hold", "sip")
CELL = (640, 360)  # contact-sheet thumbnail of a 1280x720 still
SOURCES = ("date/render.py", "date/scenes.py", "date/matrix.py", "styletest/take2.py", "styletest/take3.py",
           "kit/load.py")


def _md5(p: Path) -> str:
    h = hashlib.md5()
    with open(p, "rb") as f:
        for chunk in iter(lambda: f.read(1 << 20), b""):
            h.update(chunk)
    return h.hexdigest()


def renderer_hash() -> str:
    root = Path(__file__).resolve().parents[1]
    return hashlib.sha1(b"".join((root / s).read_bytes() for s in SOURCES)).hexdigest()[:12]


def mirror_cast(src: str, dest: Path) -> Path:
    """The published cast as a local folder: `gcloud storage rsync` from a gs:// prefix, or `src` itself."""
    if not src.startswith("gs://"):
        return Path(src)
    dest.mkdir(parents=True, exist_ok=True)
    cmd = ["gcloud", "storage", "rsync", "-r", "--delete-unmatched-destination-objects", src, str(dest)]
    if acct := os.environ.get("DMA_GCP_ACCOUNT"):
        cmd.insert(2, f"--account={acct}")
    subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL)
    return dest


def kit_dir(cast: Path, spec: str, out: Path) -> tuple[Path, str]:
    """(unpacked kit folder, md5 of its kit.zip) for "id/scheme", unpacked once per content."""
    from ..kit.build import unpack

    z = cast / spec / "kit.zip"
    md5 = _md5(z)
    d = out / "kits" / spec.replace("/", "__") / md5[:12]
    if not (d / "kit.json").exists():
        unpack(z, d)
    return d, md5


def ready_scenes(work: Path, only: list[str] | None = None) -> list[S.Scene]:
    return [sc for slug, sc in S.SCENES.items() if sc.plate_path(work).exists() and (not only or slug in only)]


def timeline(scene: str, cast: dict, pose: str = "rest", talker: str = "ada") -> R.Timeline:
    """A held moment: `talker` mid-word (mouth open) in `pose`, the other listening in its rest pose, both looking
    at each other."""
    tracks = {}
    for slot in ("ada", "bram"):
        tr = R.Track()
        tr.sched = [(0.0, pose if slot == talker else "rest")]
        tr.look = [(0.0, R.GAZE[slot]["partner"])]
        if slot == talker:
            tr.speech = [(0.0, 99.0, [(0.0, "C")])]
        tracks[slot] = tr
    return R.Timeline(99.0, [], tracks, cast=cast, scene=scene)


_ASSETS: dict = {}


def _assets(work: Path, cast: dict, scene: str) -> dict:
    """`render.assets`, memoised per scene and per kit and slot (rig building is the slow part)."""
    from ..kit import load as KL
    from ..styletest import take2 as T
    from ..styletest import take3 as K

    sc = S.resolve(scene, work)
    if ("scene", sc.slug) not in _ASSETS:
        bg, _, _ = T.background(work, sc.plate_path(work))
        table, under, candle = K.table_layers(bg, sc.table_rgb, sc.candle, sc.table_material)
        _ASSETS[("scene", sc.slug)] = {"bg": bg, "table": table, "under": under, "candle": candle,
                                       "rim": {"color": sc.rim_rgb, "source": sc.rim_from}, "scene": sc.slug}
    rigs, heads = {}, {}
    for k, slot in enumerate(("ada", "bram")):
        key = ("rig", cast[slot], k)
        if key not in _ASSETS:
            _ASSETS[key] = KL.rig(Path(cast[slot]), k, work / ".kit_cache")
        rigs[slot], heads[slot] = _ASSETS[key]
    return {**_ASSETS[("scene", sc.slug)], "rigs": rigs, "heads": heads}


def still(work: Path, cast: dict, scene: str, pose: str = "rest", talker: str = "ada") -> Image.Image:
    tl = timeline(scene, cast, pose, talker)
    return R.frame(1.0, _assets(work, cast, scene), tl)


def _job(job: dict) -> list[str]:
    """Every cell of one character, skipping cells whose key is unchanged."""
    import cv2

    cv2.setNumThreads(1)
    work, out = Path(job["work"]), Path(job["out"])
    done = []
    for cell in job["cells"]:
        p = out / cell["path"]
        kp = p.with_suffix(".key")
        if p.exists() and kp.exists() and kp.read_text() == cell["key"]:
            continue
        p.parent.mkdir(parents=True, exist_ok=True)
        poses = json.loads((Path(cell["cast"][cell["talker"]]) / "kit.json").read_text())["poses"]
        if cell["pose"] not in poses:
            im = Image.new("RGB", (R.W, R.H), (40, 40, 40))
            ImageDraw.Draw(im).text((40, 40), f"no {cell['pose']} pose in kit", fill=(255, 255, 0))
        else:
            im = still(work, cell["cast"], cell["scene"], cell["pose"], cell["talker"])
        im.save(p)
        kp.write_text(cell["key"])
        done.append(cell["path"])
        print(f"  {cell['path']}", flush=True)
    return done


def _label(im: Image.Image, text: str) -> Image.Image:
    from ..contact import _font

    d = ImageDraw.Draw(im)
    f = _font(18)
    w = d.textlength(text, font=f)
    d.rectangle([0, 0, w + 14, 28], fill=(0, 0, 0))
    d.text((7, 4), text, font=f, fill=(255, 230, 120))
    return im


def sheet(cells: list[tuple[Path, str]], cols: int, out: Path, crop: tuple | None = None, size=CELL) -> Path:
    thumbs = []
    for p, label in cells:
        im = Image.open(p).convert("RGB")
        if crop:
            im = im.crop(crop)
        thumbs.append(_label(im.resize(size, Image.LANCZOS), label))
    rows = (len(thumbs) + cols - 1) // cols
    s = Image.new("RGB", (size[0] * cols, size[1] * rows), (24, 22, 20))
    for k, th in enumerate(thumbs):
        s.paste(th, ((k % cols) * size[0], (k // cols) * size[1]))
    s.save(out, quality=86)
    return out


def run(out: Path, work: Path, cast_src: str = CAST, partner: str = PARTNER, only: list[str] | None = None,
        scenes: list[str] | None = None, workers: int = 6) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    cast = mirror_cast(cast_src, out / "cast")
    catalog = json.loads((cast / "catalog.json").read_text())
    chars = [c for c in catalog["characters"] if (cast / c["id"] / c["default_scheme"] / "kit.zip").exists()
             and (not only or c["id"] in only)]
    rh = renderer_hash()
    pdir, pmd5 = kit_dir(cast, partner, out)
    plates = {sc.slug: _md5(sc.plate_path(work))[:12] for sc in ready_scenes(work, scenes)}
    jobs, versions = [], {"renderer": rh, "partner": f"{partner}@{pmd5[:12]}", "plates": plates, "kits": {}}
    for c in chars:
        cells = []
        for scheme in [s["id"] for s in c["schemes"]]:
            spec = f"{c['id']}/{scheme}"
            if not (cast / spec / "kit.zip").exists():
                continue
            d, md5 = kit_dir(cast, spec, out)
            versions["kits"][spec] = md5[:12]
            base = f"{rh}:{pmd5[:12]}:{md5[:12]}"
            if scheme == c["default_scheme"]:
                for slug, pm in plates.items():
                    cells.append({"path": f"cells/{slug}/{c['id']}.png", "scene": slug, "pose": "rest", "talker": "ada",
                                  "cast": {"ada": str(d), "bram": str(pdir)}, "key": f"{base}:{pm}"})
                for pose in POSES:
                    cells.append({"path": f"poses/{c['id']}__{pose}.png", "scene": S.CAFE, "pose": pose,
                                  "talker": "ada", "cast": {"ada": str(d), "bram": str(pdir)},
                                  "key": f"{base}:{plates.get(S.CAFE, '')}:{pose}"})
            cells.append({"path": f"schemes/{c['id']}__{scheme}.png", "scene": S.CAFE, "pose": "rest", "talker": "bram",
                          "cast": {"ada": str(pdir), "bram": str(d)}, "key": f"{base}:{plates.get(S.CAFE, '')}"})
        jobs.append({"work": str(work), "out": str(out), "cells": cells})
    with mp.get_context("spawn").Pool(workers) as pool:
        drawn = sum(len(d) for d in pool.imap_unordered(_job, jobs))
    sheets = []
    for slug in plates:
        sheets.append(sheet([(out / f"cells/{slug}/{c['id']}.png", c["id"]) for c in chars], 4,
                            out / f"sheet_{slug}.jpg"))
    sch = [(out / f"schemes/{c['id']}__{s['id']}.png", f"{c['id']} {s['id']}") for c in chars for s in c["schemes"]
           if (out / f"schemes/{c['id']}__{s['id']}.png").exists()]
    sheets.append(sheet(sch, 8, out / "schemes.jpg", crop=(600, 40, 1280, 720), size=(340, 340)))
    sheets.append(sheet([(out / f"poses/{c['id']}__{p}.png", f"{c['id']} {p}") for c in chars for p in POSES], 4,
                        out / "poses.jpg", crop=(0, 0, 720, 720), size=(360, 360)))
    (out / "versions.json").write_text(json.dumps(versions, indent=1, sort_keys=True))
    print(f"{drawn} cells drawn, {len(chars)} characters x {len(plates)} scenes; sheets in {out}", flush=True)
    return {"drawn": drawn, "sheets": [str(s) for s in sheets], "versions": versions}


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="studio date matrix", description="launch-gate stills (Bible 13:3:3a)")
    ap.add_argument("out", type=Path)
    ap.add_argument("--work", type=Path, required=True, help="the renderer's art folder (5:4:20), with scenes/")
    ap.add_argument("--cast", default=CAST, help="gs:// prefix or local folder of the published default cast")
    ap.add_argument("--partner", default=PARTNER, help="id/scheme seated opposite every character")
    ap.add_argument("--only", default="", help="character ids, comma separated")
    ap.add_argument("--scenes", default="", help="scene slugs, comma separated")
    ap.add_argument("--workers", type=int, default=6)
    a = ap.parse_args(argv)
    run(a.out, a.work, a.cast, a.partner, [x for x in a.only.split(",") if x] or None,
        [x for x in a.scenes.split(",") if x] or None, a.workers)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
