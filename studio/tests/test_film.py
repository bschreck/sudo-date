"""Implements 13:14:10a, 13:14:10b, 13:14:8b: the film atlas baker on a synthetic kit (no art, no paid calls) and the
parity measure. Every baked cell is the Python layer it came from, each seat's atlas is that seat's own rig, the
face drawn from cells is `take3.draw_face`'s to the byte, and the gate passes and fails where 13:14:8b says."""

from __future__ import annotations

import json
import shutil
import subprocess
from pathlib import Path

import numpy as np
import pytest
from test_kit import drawing

from dma_studio.film import bake as B
from dma_studio.film import parity as P
from dma_studio.kit import load as KL
from dma_studio.kit import measure as M
from dma_studio.styletest import take3 as K

ROOT = Path(__file__).resolve().parents[2]


@pytest.fixture(scope="module")
def baked(tmp_path_factory):
    tmp = tmp_path_factory.mktemp("film")
    kit = tmp / "kits" / "synthetic"
    kit.mkdir(parents=True)
    drawing().save(kit / "rest.png")
    drawing(seg=True, shift=(6, -4)).save(kit / "seg.png")
    drawing().save(kit / "hold.png")
    drawing(sip=True).save(kit / "sip.png")
    M.write(kit)
    metas = B.bake_kit(kit, tmp / "atlas", tmp / "cache", log=lambda s: None)
    return kit, tmp, metas


def cell(d: Path, meta: dict, name: str) -> np.ndarray:
    c = meta["cells"][name]
    a = np.frombuffer((d / "cells" / f"{name}.raw").read_bytes(), np.uint8)
    return a.reshape(c["h"], c["w"], c["c"]) if c["c"] > 1 else a.reshape(c["h"], c["w"])


def test_a_kit_gets_one_atlas_a_seat_keyed_by_its_drawings(baked):
    kit, tmp, metas = baked
    assert [m["facing"] for m in metas] == ["right", "left"]
    assert [m["slot"] for m in metas] == [0, 1]
    key = B.kit_digest(kit)
    assert [m["key"] for m in metas] == [f"{key}-right", f"{key}-left"]
    assert B.object_name(metas[0]) == f"film/atlas/{B.ATLAS_VERSION}/{key}-right.tar.zst"
    assert set(metas[0]["poses"]) == {"rest", "hold", "sip"} and "over_head" in metas[0]["poses"]["sip"]


@pytest.mark.parametrize("slot", [0, 1])
def test_every_cell_is_the_layer_it_came_from(baked, slot):
    kit, tmp, metas = baked
    meta = metas[slot]
    d = tmp / f"atlas-{meta['facing']}"
    rig, (head, face) = KL.rig(kit, slot, tmp / "cache")
    assert meta["scale"] == rig.cfg.scale and meta["x_at"] == list(rig.cfg.x_at)
    for pose, layers in meta["poses"].items():
        assert meta["lines"][pose] == list(rig.lines[pose])
        for layer, name in layers.items():
            src = getattr(rig.poses[pose], layer)
            c, i = cell(d, meta, name), meta["cells"][name]
            assert (src[i["y"]:i["y"] + i["h"], i["x"]:i["x"] + i["w"]] == c).all()
            rest = src[..., 3].copy()
            rest[i["y"]:i["y"] + i["h"], i["x"]:i["x"] + i["w"]] = 0
            assert not rest.any(), f"{pose} {layer} has visible pixels outside its cell"
    hc, i = cell(d, meta, "head"), meta["cells"]["head"]
    assert (head[i["y"]:i["y"] + i["h"], i["x"]:i["x"] + i["w"]] == hc).all()


def face_from_cells(d: Path, meta: dict, look, lid: float, brow: float, mouth: str) -> np.ndarray:
    """The face the way `dma-film` draws it (`draw.rs`, `Figure::face`), in numpy."""
    w, h = meta["head"]["size"]
    out = np.zeros((h, w, 4), np.uint8)
    i = meta["cells"]["head"]
    out[i["y"]:i["y"] + i["h"], i["x"]:i["x"] + i["w"]] = cell(d, meta, "head")
    for e in meta["eyes"]:
        x0, y0, x1, y1 = e["box"]
        hull = cell(d, meta, e["hull"]) > 0
        px, py = e["center"][0] - x0 + look[0], e["center"][1] - y0 + look[1]
        r = e["r"]
        la = np.zeros((y1 - y0, x1 - x0, 4), np.uint8)

        def put(b, colour):
            m = cell(d, meta, meta["ellipses"][f"{b[2] - b[0]}x{b[3] - b[1]}"]) > 0
            for yy, xx in np.argwhere(m):
                X, Y = b[0] - 1 + xx, b[1] - 1 + yy
                if 0 <= X < la.shape[1] and 0 <= Y < la.shape[0]:
                    la[Y, X] = colour

        put([int(px - r), int(py - r * 1.04), int(px + r), int(py + r * 1.04)], K.INK + (255,))
        hr = r * 0.3
        put([int(px + r * 0.22 - hr), int(py - r * 0.42 - hr), int(px + r * 0.22 + hr), int(py - r * 0.42 + hr)],
            (255, 255, 255, 255))
        la[..., 3] = la[..., 3] * hull
        if lid > 0.02:
            lc = cell(d, meta, e["lids"][str(lid)])
            la = np.where(lc[..., 3:] > 0, lc, la)
        box = out[y0:y1, x0:x1]
        box[:] = np.where(la[..., 3:] == 255, la, box)
    for b in meta["brows"]:
        s = cell(d, meta, b["cell"])
        y = round(b["y"] - brow)
        sl = out[y:y + s.shape[0], b["x"]:b["x"] + s.shape[1]]
        sl[:] = np.where(s[..., 3:] == 255, s, sl)
    m = meta["mouths"][mouth]
    s, i = cell(d, meta, m), meta["cells"][m]
    sl = out[i["y"]:i["y"] + i["h"], i["x"]:i["x"] + i["w"]]
    sl[:] = np.where(s[..., 3:] > 0, s, sl)
    return out


@pytest.mark.parametrize("look,lid,brow,mouth", [((0.0, 0.0), 0.0, 0.0, "smile"), ((6.5, 0.0), 0.45, 9.0, "wide"),
                                                 ((-5.0, 13.0), 0.6, 3.0, "closed"), ((4.0, 12.0), 1.0, 1.5, "O"),
                                                 ((2.37, -6.91), 0.0, 12.0, "small")])
def test_the_face_from_cells_is_draw_face_to_the_byte(baked, look, lid, brow, mouth):
    kit, tmp, metas = baked
    for slot in (0, 1):
        meta = metas[slot]
        rig, (head, face) = KL.rig(kit, slot, tmp / "cache")
        want = K.draw_face(head, face, look, lid, brow, mouth)
        got = face_from_cells(tmp / f"atlas-{meta['facing']}", meta, look, lid, brow, mouth)
        vis = (want[..., 3] > 0) | (got[..., 3] > 0)
        assert (want[..., 3] == got[..., 3]).all()
        assert (want[vis] == got[vis]).all()


def test_the_rust_loader_reads_the_bake(baked):
    kit, tmp, metas = baked
    binary = ROOT / "target" / "release" / "dma-film"
    if not binary.exists():
        pytest.skip("cargo build --release -p dma-film first")
    z = B.pack(tmp / "atlas-left")
    out = json.loads(subprocess.run([str(binary), "atlas", str(z)], check=True, capture_output=True, text=True).stdout)
    assert out["kind"] == "character" and out["facing"] == "left" and out["poses"] == ["hold", "rest", "sip"]


def test_the_gate_passes_and_fails_where_it_should():
    a = np.full((720, 1280, 3), 120, np.uint8)
    assert P.measure(a, a.copy(), [0, 0, 1280, 720])["ok"]
    b = a.copy()
    b[10:17, 10:17] += 30  # 49 px over 24: a patch too large
    r = P.measure(a, b, [0, 0, 1280, 720])
    assert r["patch"] == 49 and not r["ok"]
    b = a.copy()
    b[10:16, 10:16] += 30  # 36 px: allowed
    assert P.measure(a, b, [0, 0, 1280, 720])["ok"]
    b = a.copy()
    b[700, 1200] += 1  # outside the figures' box
    assert not P.measure(a, b, [0, 0, 1000, 600])["ok"]
    b = a.copy()
    b[660:720, 140:1140] += 40  # inside the caption panel: its own measure
    assert P.measure(a, b, [0, 0, 1280, 600], [140, 660, 1140, 720])["caption"] == 40.0


def test_a_packed_atlas_holds_its_folder(baked, tmp_path):
    kit, tmp, metas = baked
    if not shutil.which("zstd"):
        pytest.skip("no zstd")
    z = B.pack(tmp / "atlas-right")
    subprocess.run(["sh", "-c", f"zstd -dc '{z}' | tar -xf - -C '{tmp_path}'"], check=True)
    assert (tmp_path / "atlas.json").read_bytes() == (tmp / "atlas-right" / "atlas.json").read_bytes()


def test_a_pointer_names_each_facing_or_a_scene_pack_and_its_song_styles():
    """13:14:3l: what the server reads to find a seat's atlases and a scene's pack and songs."""
    from dma_studio.date import music

    seat = [(Path("a"), {"kind": "character", "facing": f, "atlas_version": B.ATLAS_VERSION, "key": f"k-{f}"})
            for f in ("right", "left")]
    assert B.pointer(seat) == {"right": f"film/atlas/{B.ATLAS_VERSION}/k-right.tar.zst",
                               "left": f"film/atlas/{B.ATLAS_VERSION}/k-left.tar.zst"}
    scene = [(Path("s"), {"kind": "scene", "atlas_version": B.ATLAS_VERSION, "key": "moon-1", "music": [1, 99]})]
    assert B.pointer(scene) == {"pack": f"film/scene/{B.ATLAS_VERSION}/moon-1.tar.zst", "music": [music.STYLES[1]]}
    assert B.ref_object("kit-abc") == f"film/ref/{B.ATLAS_VERSION}/kit-abc.json"


def test_the_kit_worker_skips_the_film_bake_without_a_bucket(monkeypatch, tmp_path):
    from dma_studio.kit import worker as W

    monkeypatch.delenv("DMA_GCS_BUCKET", raising=False)
    assert W.bake_atlases({"job_id": "j"}, tmp_path, tmp_path) is False
    monkeypatch.setenv("DMA_GCS_BUCKET", "b")
    monkeypatch.setattr(B, "publish_kit", lambda *a, **k: (_ for _ in ()).throw(RuntimeError("no art")))
    assert W.bake_atlases({"job_id": "j"}, tmp_path, tmp_path, log=lambda m: None) is False
