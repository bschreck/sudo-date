"""Implements 13:14:3, 13:14:3a, 13:14:3c, 13:14:3d, 13:14:3e, 13:14:3g, 13:14:3h, 13:14:3j, 13:14:3k, 13:14:3l, 13:14:10a, 14:2:1x: the film atlas baker.

A character atlas is the Python renderer's own layers of one kit (or built-in rig) in one seat, made once by that
renderer's code (`render.slot_rig`, `take2.build_poses`, `take3.build_head` and `take3.draw_face`'s pieces) and
written as cells the Rust renderer (`dma-film::atlas`) loads: per pose drawing the body without its head, the lap,
the front layer and the sip's over-head layer; the head with eyes and mouth blank; the face's small cells (the five
mouths, the three lowered lids of each eye, each eye's clip, the pupil and highlight ellipses at every size a gaze
can make, the brows); and the numbers that place them. A kit gets one atlas a seat, since its mirrored rig is not
an exact flip of its own (13:14:3g).

A scene pack is a scene's plate, under-table shade, drawn table and candle on the 2x canvas (13:14:3c).

Run: python -m dma_studio.film.bake KIT_DIR OUT [--work WORK]        (a kit: OUT-right and OUT-left)
     python -m dma_studio.film.bake --builtin ada|bram OUT --work WORK  (a built-in rig, its own seat)
     python -m dma_studio.film.bake --scene SLUG OUT --work WORK
     add --pack to write OUT.tar.zst too, --upload BUCKET to put it at its key (13:14:3d), and --ref REF to point
     `film/ref/<ATLAS_VERSION>/REF.json` at it (13:14:3l)
     python -m dma_studio.film.bake --art BUCKET --work WORK [--only REF,...] [--force]
        bakes and publishes the built-in rigs, the scenes and the default cast, skipping what is current (13:14:3l)
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

from ..styletest import take2 as T
from ..styletest import take3 as K

ATLAS_VERSION = "atlas-1"  # 13:14:3d: changes when the baker's pixels or layout change
LIDS = (0.45, 0.6, 1.0)  # the lowered lids `render.frame` draws (blink half, sipping, shut)
MOUTHS = ("closed", "small", "wide", "O", "smile")
MARGIN = 2  # px kept around a cell's visible pixels: bilinear sampling reads the colour under zero alpha there
LAYERS = ("body", "lap", "front", "over_head")


class Cells:
    """Writes cells as raw bytes (`cells/<name>.raw`, rows top to bottom, RGBA or one channel) and records them."""

    def __init__(self, out: Path):
        self.out = out
        (out / "cells").mkdir(parents=True, exist_ok=True)
        self.index: dict[str, dict] = {}

    def put(self, name: str, a: np.ndarray, x: int = 0, y: int = 0) -> str:
        a = np.ascontiguousarray(a, dtype=np.uint8)
        ch = 1 if a.ndim == 2 else a.shape[2]
        (self.out / "cells" / f"{name}.raw").write_bytes(a.tobytes())
        self.index[name] = {"x": int(x), "y": int(y), "w": int(a.shape[1]), "h": int(a.shape[0]), "c": ch}
        return name


def crop(a: np.ndarray, margin: int = MARGIN) -> tuple[np.ndarray, int, int]:
    """The box of a layer's visible pixels grown by `margin`, colour under zero alpha kept (bilinear reads it)."""
    al = a[..., 3] > 0
    rows, cols = np.nonzero(al.any(1))[0], np.nonzero(al.any(0))[0]
    if not len(rows):
        return a[:1, :1].copy() * 0, 0, 0
    y0, y1 = max(rows[0] - margin, 0), min(rows[-1] + margin + 1, a.shape[0])
    x0, x1 = max(cols[0] - margin, 0), min(cols[-1] + margin + 1, a.shape[1])
    return a[y0:y1, x0:x1], int(x0), int(y0)


def lid_cell(box, hull: np.ndarray, skin, lash: bool, lid: float) -> np.ndarray:
    """`take3.draw_face`'s lid of one eye at one height, alone on a clear layer of the eye's box."""
    x0, y0, x1, y1 = box
    w, h = x1 - x0, y1 - y0
    la = np.zeros((h, w, 4), np.uint8)
    ys = np.nonzero(hull.any(1))[0]
    top, bot = ys.min(), ys.max()
    yl = top + (bot - top + 4) * min(lid, 1.0)
    cover = hull & (np.arange(h)[:, None] <= yl)
    la[cover] = tuple(skin) + (255,)
    cols = np.nonzero(hull.any(0))[0]
    xs = np.linspace(cols.min() - 2, cols.max() + 2, 24)
    mid = (cols.min() + cols.max()) / 2
    half = (cols.max() - cols.min()) / 2 + 2
    bow = 7 if lid > 0.9 else 3
    pts = [(x, min(yl, bot - 2) + bow * (1 - ((x - mid) / half) ** 2)) for x in xs]
    li = Image.fromarray(la, "RGBA")
    ImageDraw.Draw(li).line(pts, fill=K.INK + (255,), width=K.LINE, joint="curve")
    if lash and lid > 0.9:
        ImageDraw.Draw(li).line([(pts[-1][0], pts[-1][1]), (pts[-1][0] + 10, pts[-1][1] - 6)], fill=K.INK + (255,),
                                width=K.LINE - 2)
    return np.asarray(li)


def ellipse_mask(w: int, h: int) -> np.ndarray:
    """PIL's filled ellipse in the box [1, 1, 1 + w, 1 + h] (integer corners: `draw_face` passes float corners, which
    PIL truncates, so a pupil is one of these masks put at whole pixels, 13:14:3a)."""
    im = Image.new("L", (w + 3, h + 3), 0)
    ImageDraw.Draw(im).ellipse([1, 1, 1 + w, 1 + h], fill=255)
    return np.asarray(im)


def sizes(d: float) -> range:
    return range(max(int(d) - 1, 0), int(d) + 3)


def face_cells(cells: Cells, tag: str, head: np.ndarray, face: K.Face, masks: dict) -> dict:
    """The face's small cells and the numbers that place them."""
    eyes = []
    for k, ((x0, y0, x1, y1), hull, (cx, cy), r) in enumerate(face.eyes):
        lids = {f"{lv}": cells.put(f"{tag}_eye{k}_lid{lv}", lid_cell((x0, y0, x1, y1), hull, face.skin, face.lash, lv))
                for lv in LIDS}
        for dw in sizes(2 * r):  # every ellipse a gaze can make: pupils (2r by 2.08r) and their highlights (0.6r)
            for dh in sizes(2.08 * r):
                masks.setdefault(f"{dw}x{dh}", ellipse_mask(dw, dh))
        for dw in sizes(0.6 * r):
            for dh in sizes(0.6 * r):
                masks.setdefault(f"{dw}x{dh}", ellipse_mask(dw, dh))
        eyes.append({"box": [int(x0), int(y0), int(x1), int(y1)], "center": [float(cx), float(cy)], "r": float(r),
                     "hull": cells.put(f"{tag}_eye{k}_hull", hull.astype(np.uint8) * 255), "lids": lids})
    brows = [{"cell": cells.put(f"{tag}_brow{k}", spr), "x": int(x0), "y": int(y0)}
             for k, (spr, x0, y0) in enumerate(face.brows)]
    mouths = {}
    for shape in MOUTHS:
        lay = Image.new("RGBA", (head.shape[1], head.shape[0]), (0, 0, 0, 0))
        K.draw_mouth(ImageDraw.Draw(lay), face.mouth, face.mouth_w, shape)
        a, x, y = crop(np.asarray(lay), 0)
        mouths[shape] = cells.put(f"{tag}_mouth_{shape}", a, x, y)
    return {"eyes": eyes, "brows": brows, "mouths": mouths, "skin": [int(v) for v in face.skin], "lash": bool(face.lash)}


def facing_numbers(rig: T.Rig, slot: int) -> dict:
    cfg = rig.cfg
    return {"slot": slot, "scale": float(cfg.scale), "band_to": float(cfg.band_to),
            "x_at": [float(cfg.x_at[0]), float(cfg.x_at[1])], "nb_chin": [float(v) for v in cfg.nb_chin],
            "lines": {p: [float(m), float(b)] for p, (m, b) in rig.lines.items()}}


def digest_files(paths: list[Path]) -> str:
    h = hashlib.sha256()
    for p in paths:
        h.update(p.name.encode() + b"\0" + p.read_bytes())
    return h.hexdigest()


def kit_digest(kit_dir: Path) -> str:
    """The key of a kit's atlas (13:14:3d): its `kit.json` and the drawings it names."""
    kit = json.loads((kit_dir / "kit.json").read_text())
    return digest_files([kit_dir / "kit.json"] + [kit_dir / f"{n}.png" for n in sorted(set(kit["poses"].values()))])


def bake_character(out: Path, slot: int, rig: T.Rig, head: np.ndarray, face: K.Face, name: str, key: str,
                   sip: bool, raise_: bool, log=print) -> dict:
    """One seat's atlas of a character: `slot` 0 is the left seat (facing right), 1 the right (facing left)."""
    t0 = time.monotonic()
    if out.exists():
        shutil.rmtree(out)
    cells = Cells(out)
    poses = {}
    for p, pose in rig.poses.items():
        poses[p] = {}
        for layer in LAYERS:
            a = getattr(pose, layer)
            if a is None:
                continue
            c, x, y = crop(a)
            poses[p][layer] = cells.put(f"{p}_{layer}", c, x, y)
    hc, hx, hy = crop(head)
    masks: dict = {}
    fc = face_cells(cells, "face", head, face, masks)
    ellipses = {k: cells.put(f"ellipse_{k}", m, -1, -1) for k, m in sorted(masks.items())}
    first = next(iter(rig.poses.values()))
    atlas = {"atlas_version": ATLAS_VERSION, "kind": "character", "name": name, "key": key,
             "facing": "right" if slot == 0 else "left", **facing_numbers(rig, slot),
             "size": [int(first.body.shape[1]), int(first.body.shape[0])],
             "head": {"cell": cells.put("head", hc, hx, hy), "size": [int(head.shape[1]), int(head.shape[0])]},
             "poses": poses, "sip": bool(sip), "raise": bool(raise_), **fc, "ellipses": ellipses,
             "cells": cells.index}
    (out / "atlas.json").write_text(json.dumps(atlas, indent=1))
    log(f"  atlas {name} ({atlas['facing']}): {len(cells.index)} cells, {size_mb(out):.0f} MB unpacked, written in "
        f"{time.monotonic() - t0:.0f} s")
    return atlas


def bake_kit(kit_dir: Path, out: Path, cache: Path, log=print) -> list[dict]:
    """A kit's two atlases, one a seat (`OUT-right` for the left seat, `OUT-left` for the right; 13:14:3g)."""
    from ..kit import load as KL

    kit = json.loads((kit_dir / "kit.json").read_text())
    key = kit_digest(kit_dir)
    name = f"{kit_dir.parent.name}/{kit_dir.name}"
    metas = []
    for slot, facing in ((0, "right"), (1, "left")):
        rig, (head, face) = KL.rig(kit_dir, slot, cache)
        metas.append(bake_character(out.with_name(f"{out.name}-{facing}"), slot, rig, head, face, name,
                                    f"{key}-{facing}", KL.can_sip(kit_dir), "raise" in kit["poses"], log))
    return metas


def bake_builtin(who: str, work: Path, out: Path, log=print) -> dict:
    """A built-in rig's atlas, for its own seat only (Ada sits left facing right, Bram right facing left)."""
    from ..date import render as R

    slot = 0 if who == "ada" else 1
    rig, (head, face) = R.slot_rig(work, who)
    files = sorted({work / f"{n}.png" for n in rig.cfg.poses.values()})
    return bake_character(out, slot, rig, head, face, who, f"builtin-{who}-{digest_files(files)}",
                          who in R.can_sip(work), who in R.can_raise(), log)


def bake_scene(slug: str, work: Path, out: Path, log=print) -> dict:
    """A scene pack (13:14:3c): the canvas-sized plate, under-table shade (per channel, already raised to the
    shade's cooler power), drawn table and candle, and the scene's numbers."""
    from ..date import render as R
    from ..date import scenes as S

    t0 = time.monotonic()
    sc = S.resolve(slug, work)
    if sc.slug != slug.replace("_", "-"):
        raise SystemExit(f"scene {slug!r} cannot be drawn from {work}")
    if out.exists():
        shutil.rmtree(out)
    (out / "cells").mkdir(parents=True)
    bg, _, _ = T.background(work, sc.plate_path(work))
    table, under, candle = K.table_layers(bg, sc.table_rgb, sc.candle, sc.table_material)
    under_k = (under[..., None] ** R.UNDER_POW).astype(np.float32)
    (out / "cells" / "bg.raw").write_bytes(np.ascontiguousarray(np.asarray(bg.convert("RGB"))).tobytes())
    (out / "cells" / "under_k.raw").write_bytes(np.ascontiguousarray(under_k).astype("<f4").tobytes())
    (out / "cells" / "table.raw").write_bytes(np.ascontiguousarray(table).tobytes())
    (out / "cells" / "candle.raw").write_bytes(np.ascontiguousarray(np.asarray(candle)).tobytes())
    plate = digest_files([sc.plate_path(work)])
    pack = {"atlas_version": ATLAS_VERSION, "kind": "scene", "slug": sc.slug, "key": f"{sc.slug}-{plate}",
            "size": [T.W * T.SS, T.H * T.SS], "rim_rgb": list(sc.rim_rgb), "rim_from": list(sc.rim_from),
            "music": list(sc.music), "candle": sc.candle, "table_material": sc.table_material}
    (out / "scene.json").write_text(json.dumps(pack, indent=1))
    log(f"  scene {sc.slug}: {size_mb(out):.0f} MB unpacked, baked in {time.monotonic() - t0:.0f} s")
    return pack


def size_mb(d: Path) -> float:
    return sum(p.stat().st_size for p in d.rglob("*") if p.is_file()) / 1e6


def pack(d: Path) -> Path:
    """`d` as `d.tar.zst` (13:14:3d)."""
    out = d.with_name(d.name + ".tar.zst")
    with tempfile.TemporaryDirectory() as tmp:
        tar = Path(tmp) / "a.tar"
        subprocess.run(["tar", "-cf", str(tar), "-C", str(d), "."], check=True, env={**os.environ, "COPYFILE_DISABLE": "1"})
        subprocess.run(["zstd", "-q", "-f", "-T0", "-10", str(tar), "-o", str(out)], check=True)
    return out


def object_name(meta: dict) -> str:
    """Where a baked atlas or scene pack lives in the bucket (13:14:3d)."""
    kind = "atlas" if meta["kind"] == "character" else "scene"
    return f"film/{kind}/{meta['atlas_version']}/{meta['key']}.tar.zst"


def ref_object(ref: str) -> str:
    """The pointer the server reads to find a seat's atlases or a scene's pack (13:14:3l)."""
    return f"film/ref/{ATLAS_VERSION}/{ref}.json"


def pointer(done: list[tuple[Path, dict]]) -> dict:
    """What a pointer names: each facing's atlas, or a scene's pack and the texts of its song styles (13:14:3l)."""
    from ..date import music

    out: dict = {}
    for _, meta in done:
        if meta["kind"] == "scene":
            out["pack"] = object_name(meta)
            out["music"] = [music.STYLES[i] for i in meta.get("music", []) if 0 <= i < len(music.STYLES)]
        else:
            out[meta["facing"]] = object_name(meta)
    return out


def publish(bucket: str, ref: str | None, done: list[tuple[Path, dict]], log=print) -> dict:
    """Packs and uploads each baked folder at its key and, with `ref`, writes the pointer to them (13:14:3l)."""
    from .. import cloud

    for d, meta in done:
        z = pack(d)
        cloud.put(bucket, object_name(meta), z)
        log(f"  uploaded gs://{bucket}/{object_name(meta)} ({z.stat().st_size / 1e6:.1f} MB)")
    p = pointer(done)
    if ref:
        with tempfile.TemporaryDirectory() as td:
            f = Path(td) / "ref.json"
            f.write_text(json.dumps(p, indent=1))
            cloud.put(bucket, ref_object(ref), f)
        log(f"  pointed gs://{bucket}/{ref_object(ref)} at it")
    return p


def current(bucket: str, ref: str, keys: list[str]) -> bool:
    """Whether the pointer already names exactly these keys' objects."""
    from .. import cloud

    with tempfile.TemporaryDirectory() as td:
        f = Path(td) / "ref.json"
        if not cloud.get(bucket, ref_object(ref), f):
            return False
        named = {v for v in json.loads(f.read_text()).values() if isinstance(v, str)}
    return all(any(k in o for o in named) for k in keys)


def publish_kit(kit_dir: Path, ref: str, bucket: str, cache: Path, log=print) -> dict:
    """A kit's two atlases baked, uploaded and pointed at (13:14:3l): the kit worker's last step."""
    with tempfile.TemporaryDirectory() as td:
        out = Path(td) / "atlas"
        metas = bake_kit(kit_dir, out, cache, log)
        done = [(out.with_name(f"{out.name}-{m['facing']}"), m) for m in metas]
        return publish(bucket, ref, done, log)


def art(bucket: str, work: Path, only: set[str] | None = None, force: bool = False, log=print) -> list[str]:
    """`deploy/upload-art.sh`'s part (13:14:3l): the built-in rigs, every scene the work folder can draw, and every
    default character's scheme in the bucket's catalog, each baked and published unless its pointer is current."""
    from .. import cloud
    from ..date import render as R
    from ..date import scenes as S
    from ..kit.build import unpack

    done: list[str] = []
    want = lambda ref: only is None or ref in only  # noqa: E731
    for who in ("ada", "bram"):
        ref = f"builtin-{who}"
        if not want(ref):
            continue
        rig_cfg = R.slot_rig(work, who)[0].cfg
        key = digest_files(sorted({work / f"{n}.png" for n in rig_cfg.poses.values()}))
        if not force and current(bucket, ref, [key]):
            log(f"{ref}: current")
            continue
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / who
            publish(bucket, ref, [(out, bake_builtin(who, work, out, log))], log)
        done.append(ref)
    for slug, sc in {**S.SCENES, **S.CONFESSIONALS}.items():  # 14:2:1x: the confessional sets too
        ref = f"scene-{slug}"
        if not want(ref) or not sc.plate_path(work).exists():
            continue
        if not force and current(bucket, ref, [f"{slug}-{digest_files([sc.plate_path(work)])}"]):
            log(f"{ref}: current")
            continue
        with tempfile.TemporaryDirectory() as td:
            out = Path(td) / slug
            publish(bucket, ref, [(out, bake_scene(slug, work, out, log))], log)
        done.append(ref)
    with tempfile.TemporaryDirectory() as td:
        cat = Path(td) / "catalog.json"
        chars = json.loads(cat.read_text())["characters"] if cloud.get(bucket, "default_cast/catalog.json", cat) else []
        for c in chars:
            for sch in c.get("schemes", []):
                ref = f"default-{c['id']}-{sch['id']}"
                if not want(ref):
                    continue
                z = Path(td) / f"{c['id']}-{sch['id']}.zip"
                if not cloud.get(bucket, f"default_cast/{c['id']}/{sch['id']}/kit.zip", z):
                    log(f"{ref}: no kit.zip")
                    continue
                kit = unpack(z, Path(td) / f"{c['id']}-{sch['id']}")
                if not force and current(bucket, ref, [kit_digest(kit)]):
                    log(f"{ref}: current")
                    continue
                publish_kit(kit, ref, bucket, work / ".kit_cache", log)
                done.append(ref)
    return done


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="dma_studio.film.bake", description="bake film atlases (Bible 13:14:3)")
    ap.add_argument("src", nargs="?", type=Path, help="a kit folder")
    ap.add_argument("out", type=Path, nargs="?", help="the baked folder (not with --art)")
    ap.add_argument("--work", type=Path, help="the style test's art folder (5:4:20)")
    ap.add_argument("--builtin", choices=("ada", "bram"))
    ap.add_argument("--scene")
    ap.add_argument("--pack", action="store_true", help="also write OUT.tar.zst")
    ap.add_argument("--upload", metavar="BUCKET", help="put OUT.tar.zst at its key in the bucket")
    ap.add_argument("--ref", help="with --upload: point film/ref/<ATLAS_VERSION>/REF.json at it (13:14:3l)")
    ap.add_argument("--art", metavar="BUCKET", help="bake and publish the built-ins, scenes and default cast")
    ap.add_argument("--only", help="with --art: only these comma-separated refs")
    ap.add_argument("--force", action="store_true", help="with --art: bake even what is current")
    a = ap.parse_args(argv)
    if a.art:
        if a.work is None:
            ap.error("--art needs --work")
        only = set(a.only.split(",")) if a.only else None
        print(f"published {len(art(a.art, a.work, only, a.force))}")
        return 0
    if a.out is None:
        if a.src is None or not (a.scene or a.builtin):
            ap.error("OUT is required")
        a.out, a.src = a.src, None
    if a.scene:
        done = [(a.out, bake_scene(a.scene, a.work, a.out))]
    elif a.builtin:
        done = [(a.out, bake_builtin(a.builtin, a.work, a.out))]
    else:
        if a.src is None:
            ap.error("a kit folder, --builtin or --scene is needed")
        cache = (a.work or Path(tempfile.gettempdir())) / ".kit_cache"
        done = [(a.out.with_name(f"{a.out.name}-{m['facing']}"), m) for m in bake_kit(a.src, a.out, cache)]
    if a.upload:
        publish(a.upload, a.ref, done)
        return 0
    for d, meta in done:
        if a.pack:
            z = pack(d)
            print(f"  packed {z.name}: {z.stat().st_size / 1e6:.1f} MB")
    return 0


if __name__ == "__main__":
    sys.exit(main())
