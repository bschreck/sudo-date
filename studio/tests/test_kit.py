"""Implements 13:3:1d: kit measuring, checks, mirroring and rigging on synthetic drawings (no paid calls, no art)."""

from __future__ import annotations

import json
import zipfile

import numpy as np
import pytest
from PIL import Image, ImageDraw

from dma_studio.kit import build as B
from dma_studio.kit import load as KL
from dma_studio.kit import measure as M

from dma_studio.kit.synthetic import BG, COAT, H, INK, SKIN, W, drawing  # noqa: F401


@pytest.fixture
def kit_dir(tmp_path):
    d = tmp_path / "kit"
    d.mkdir()
    drawing().save(d / "rest.png")
    drawing(seg=True, shift=(6, -4)).save(d / "seg.png")  # the edit may nudge the drawing a little
    drawing().save(d / "hold.png")
    drawing(sip=True).save(d / "sip.png")
    return d


def test_measure_finds_head_features_and_sip(kit_dir):
    k = M.write(kit_dir)
    x0, y0, x1, y1 = k["head_box"]
    assert abs(x0 - 360) < 12 and abs(x1 - 840) < 12 and abs(y0 - 150) < 12 and abs(y1 - 700) < 12
    eyes = k["features"]["eyes"]
    assert len(eyes) == 2 and eyes[0][0] < 470 < eyes[0][2] and eyes[1][0] < 640 < eyes[1][2]
    assert abs(k["features"]["mouth"][0] - 600) < 8 and abs(k["features"]["mouth"][1] - 590) < 10
    assert k["sip_front"] and k["poses"] == {"rest": "rest", "hold": "hold", "sip": "sip"}
    sx, sy = k["features"]["skin"]
    assert np.abs(np.asarray(Image.open(kit_dir / "rest.png"))[sy, sx].astype(int) - SKIN).sum() < 20


def test_kits_without_eye_whites_or_band_are_rejected(tmp_path):
    d = tmp_path / "k"
    d.mkdir()
    drawing(eyes_white=False).save(d / "rest.png")
    drawing(seg=True).save(d / "seg.png")
    drawing().save(d / "hold.png")
    with pytest.raises(M.KitRejected, match="eye"):
        M.measure(d)
    no_band = drawing()
    ImageDraw.Draw(no_band).rectangle([0, 1200, W, H], fill=BG)
    no_band.save(d / "rest.png")
    with pytest.raises(M.KitRejected, match="band"):
        M.measure(d)


def test_mirroring_flips_every_coordinate(kit_dir):
    k = M.write(kit_dir)
    m = KL.mirror(k)
    assert m["facing"] == "left" and KL.mirror(m)["features"] == k["features"]
    assert m["head_box"][0] == W - k["head_box"][2]
    assert m["nb_chin"] == [W - 1 - k["nb_chin"][0], k["nb_chin"][1]]
    mm, bb = m["band"]
    m0, b0 = k["band"]
    for x in (0, 300, 1100):  # the band's edge is the same line, flipped
        assert abs((mm * (W - 1 - x) + bb) - (m0 * x + b0)) < 1e-6


def test_a_kit_rigs_in_both_slots(kit_dir, tmp_path):
    M.write(kit_dir)
    for slot in (0, 1):
        rig, (head, face) = KL.rig(kit_dir, slot, tmp_path / "cache")
        assert set(rig.poses) == {"rest", "hold", "sip"} and rig.poses["sip"].over_head is not None
        assert head.shape[2] == 4 and len(face.eyes) == 2
        ref = KL._ref(slot)
        k = json.loads((kit_dir / "kit.json").read_text())
        kit_span = KL._eye_to_chin(k["features"]["eyes"], k["nb_chin"])
        ref_span = KL._eye_to_chin(KL.K.FEATURES[ref.name]["eyes"], ref.nb_chin)
        assert abs(kit_span * rig.cfg.scale - ref_span * ref.scale) < 1  # same eye-to-chin height on screen
    assert (tmp_path / "cache").exists()  # slot 1 drew from mirrored copies


def test_pack_and_unpack_refuse_odd_names(kit_dir, tmp_path):
    M.write(kit_dir)
    z = B.pack(kit_dir)
    names = zipfile.ZipFile(z).namelist()
    assert "kit.json" in names and "seg.png" not in names
    assert (B.unpack(z, tmp_path / "u") / "rest.png").exists()
    bad = tmp_path / "bad.zip"
    with zipfile.ZipFile(bad, "w") as f:
        f.writestr("../evil.png", b"x")
    with pytest.raises(M.KitRejected):
        B.unpack(bad, tmp_path / "v")


def _redraw(kit_dir, colour=(200, 30, 30)):
    """The same kit uploaded again with a new rest drawing and the same kit.json."""
    im = Image.open(kit_dir / "rest.png").convert("RGB")
    ImageDraw.Draw(im).rectangle([10, 10, 60, 60], fill=colour)
    im.save(kit_dir / "rest.png")


def test_mirrored_copies_follow_new_drawings_under_the_same_kit_json(kit_dir, tmp_path):
    """13:3:3a: the right slot's mirrored cache is keyed on the drawings, so a re-uploaded kit is not served stale."""
    M.write(kit_dir)
    cache = tmp_path / "cache"
    first, k = KL.prepare(kit_dir, 1, cache)
    before = (kit_dir / "kit.json").read_text()
    _redraw(kit_dir)
    assert (kit_dir / "kit.json").read_text() == before
    second, _ = KL.prepare(kit_dir, 1, cache)
    assert second != first
    px = Image.open(second / f"{k['poses']['rest']}.png").convert("RGB").getpixel((W - 1 - 30, 30))
    assert px == (200, 30, 30)  # the new drawing, mirrored
    assert KL.prepare(kit_dir, 1, cache)[0] == second  # unchanged kit: the cache is reused


def test_spend_is_capped(tmp_path, monkeypatch):
    monkeypatch.setattr(B, "LEDGER", tmp_path / "ledger.jsonl")
    monkeypatch.setattr(B, "CAP_USD", 0.2)
    B._book("a", 0.15)
    with pytest.raises(RuntimeError, match="cap"):
        B._book("b", 0.15)


def test_kit_worker_reports_rejections_and_uploads(kit_dir, tmp_path, monkeypatch):
    from dma_studio.kit import worker as KW

    calls = []

    class Fake:
        def __init__(self, jobs):
            self.jobs = list(jobs)

        def claim(self):
            return self.jobs.pop(0) if self.jobs else None

        def fetch(self, job, what, dest):
            dest.write_bytes((kit_dir / "rest.png").read_bytes())
            return dest

        def upload(self, job, z):
            calls.append(("upload", job["job_id"], z.name))

        def fail(self, job, error, rejected):
            calls.append(("fail", job["job_id"], rejected))

    def fake_build(out, work, design=None, describe=None, reference=None, seed=0):
        if describe == "broken":
            raise M.KitRejected("two eyes were not found")
        return B.pack(kit_dir)

    M.write(kit_dir)
    monkeypatch.setattr(B, "build", fake_build)
    jobs = [{"job_id": "j1", "attempt": 1, "kind": "upload", "description": "fox", "has_design": True, "has_reference": False},
            {"job_id": "j2", "attempt": 1, "kind": "order", "description": "broken", "has_design": False, "has_reference": False}]
    srv = Fake(jobs)
    KW.serve(srv, tmp_path, tmp_path / "root", once=True)
    KW.serve(srv, tmp_path, tmp_path / "root", once=True)
    assert calls == [("upload", "j1", "kit.zip"), ("fail", "j2", True)]


def test_a_glasses_frame_splitting_the_head_is_joined(kit_dir):
    seg = drawing(seg=True)
    ImageDraw.Draw(seg).rectangle([360, 392, 840, 406], fill=INK)  # the frame and temples, ear to ear
    seg.save(kit_dir / "seg.png")
    x0, y0, x1, y1 = M.write(kit_dir)["head_box"]
    assert abs(y0 - 150) < 12 and abs(y1 - 700) < 12


def test_a_standing_figure_or_a_grey_band_is_rejected(kit_dir):
    standing = drawing()
    d = ImageDraw.Draw(standing)
    d.rectangle([0, 1300, W, H], fill=BG)
    d.rectangle([450, 1300, 750, H], fill=COAT, outline=INK, width=10)  # legs below a thin table bar
    standing.save(kit_dir / "rest.png")
    with pytest.raises(M.KitRejected, match="below the table band"):
        M.measure(kit_dir)
    drawing().save(kit_dir / "rest.png")
    grey = drawing()
    ImageDraw.Draw(grey).rectangle([0, 1262, W, H], fill=(120, 140, 120))
    grey.save(kit_dir / "hold.png")
    with pytest.raises(M.KitRejected, match="lost the green"):
        M.measure(kit_dir)


def test_hair_below_the_chin_does_not_count_as_head(kit_dir):
    drawing(braids=True).save(kit_dir / "rest.png")
    drawing(seg=True, braids=True).save(kit_dir / "seg.png")
    drawing(braids=True).save(kit_dir / "hold.png")
    drawing(sip=True, braids=True).save(kit_dir / "sip.png")
    k = M.write(kit_dir)  # crown to chin is 550 of 1400 px, though the braids reach 1150
    assert abs(k["head_box"][1] - 150) < 12 and abs(k["nb_chin"][1] - 700) < 12


def test_cloud_spend_is_reserved_in_the_shared_ledger(tmp_path, monkeypatch):
    from dma_studio import cloud

    store = {"data": b"", "gen": 0}
    other = {"done": False}

    def read(bucket, name):
        return store["data"], store["gen"]

    def write(bucket, name, data, gen):
        if not other["done"]:  # another worker reserves between our read and our write
            other["done"] = True
            store["data"] += B._row("other", 0.15).encode()
            store["gen"] += 1
        if gen != store["gen"]:
            raise cloud.Conflict(name)
        store["data"], store["gen"] = data, gen + 1

    monkeypatch.setattr(cloud, "read_versioned", read)
    monkeypatch.setattr(cloud, "write_if_generation", write)
    monkeypatch.setenv("DMA_LEDGER_BUCKET", "b")
    monkeypatch.setattr(B, "LEDGER", tmp_path / "ledger.jsonl")
    monkeypatch.setattr(B, "CAP_USD", 0.35)
    B._book("mine", 0.15)  # retried after the conflict, on top of the other worker's reservation
    assert B._spent_in(store["data"].decode()) == pytest.approx(0.30)
    with pytest.raises(RuntimeError, match="cap"):
        B._book("again", 0.15)


def test_a_white_outfit_still_gets_a_lap():
    from dma_studio.styletest import take2

    img = np.full((400, 300, 3), 255, np.uint8)
    img[:, :4] = 30  # a dark outline at the edge
    body = np.zeros((400, 300), bool)
    body[100:400, 0:300] = True
    lap = take2._lap(img, body, 0.0, 300.0)
    assert lap[300, 150, 3] == 255
