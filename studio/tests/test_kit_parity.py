"""Implements 13:14:10p: the kit parity harness passes a build against itself and names what a changed one breaks."""

from __future__ import annotations

import json
import shutil

import numpy as np
import pytest

from dma_studio.kit import parity as P


@pytest.fixture(scope="module")
def built(tmp_path_factory):
    root = tmp_path_factory.mktemp("parity")
    inputs, ref = root / "in", root / "ref"
    names = P.synthetic(inputs)
    keep = {"syn-plain", "syn-reject-eyes"}
    for n in names:
        if n not in keep:
            shutil.rmtree(inputs / n)
    P.reference(inputs, ref, log=lambda *_: None)
    return root, ref


def test_the_reference_build_has_kits_atlases_and_rejections(built):
    _, ref = built
    assert (ref / "syn-plain" / "kit.json").exists()
    for f in ("right", "left"):
        a = json.loads((ref / "syn-plain" / f"atlas-{f}" / "atlas.json").read_text())
        assert a["cells"]
    assert "eye" in (ref / "syn-reject-eyes" / "rejected.txt").read_text()


def test_a_build_matches_itself(built, tmp_path):
    root, ref = built
    rep = P.compare(ref, ref, tmp_path / "out")
    assert rep["pass"], rep
    assert (tmp_path / "out" / "parity.json").exists()


def test_changes_past_the_threshold_are_named(built, tmp_path):
    _, ref = built
    cand = tmp_path / "cand"
    shutil.copytree(ref, cand)
    k = json.loads((cand / "syn-plain" / "kit.json").read_text())
    k["head_box"][0] += 3  # a coordinate 3 px off
    (cand / "syn-plain" / "kit.json").write_text(json.dumps(k))
    atlas = cand / "syn-plain" / "atlas-right"
    a = json.loads((atlas / "atlas.json").read_text())
    name, meta = next((n, m) for n, m in a["cells"].items() if m["w"] * m["h"] > 400)
    cell = P.load_cell(atlas, name, meta).copy()
    cell[: cell.shape[0] // 2] = 255 - cell[: cell.shape[0] // 2]
    (atlas / "cells" / f"{name}.raw").write_bytes(cell.tobytes())
    (cand / "syn-reject-eyes" / "rejected.txt").write_text("the eyebrows were not found\n")
    rep = P.compare(ref, cand, tmp_path / "out")
    assert not rep["pass"]
    plain = next(c for c in rep["cases"] if c["case"] == "syn-plain")
    assert any(f.startswith("kit.json head_box[0]") for f in plain["fails"]), plain["fails"]
    assert any(f.startswith(f"cell right/{name}") for f in plain["fails"]), plain["fails"]
    assert plain["worst_image"]["name"] == f"right/{name}"
    assert (tmp_path / "out" / "syn-plain.png").exists()
    eyes = next(c for c in rep["cases"] if c["case"] == "syn-reject-eyes")
    assert eyes["fails"] and "rejected for" in eyes["fails"][0]


def test_small_differences_pass():
    a = np.full((40, 40, 4), 100, np.uint8)
    b = a.copy()
    b[0, 0, 0] = 110
    assert P.image_ok(P.image_metrics(a, b))
    fails, _ = P.compare_json({"head_box": [10, 20], "scale_band": [0.21]}, {"head_box": [11.5, 20], "scale_band": [0.215]})
    assert not fails
    assert P._reason("the head is 61% of the drawing") == P._reason("the head is 64% of the drawing")


def test_kit_only_ignores_atlases_and_names_failed_candidates(built, tmp_path):
    _, ref = built
    cand = tmp_path / "cand"
    for n in ("syn-plain", "syn-reject-eyes"):
        (cand / n).mkdir(parents=True)
    shutil.copy(ref / "syn-plain" / "kit.json", cand / "syn-plain" / "kit.json")
    (cand / "syn-reject-eyes" / "error.txt").write_text("panicked")
    rep = P.compare(ref, cand, tmp_path / "out", kit_only=True)
    by = {c["case"]: c for c in rep["cases"]}
    assert by["syn-plain"]["pass"], by["syn-plain"]
    assert not by["syn-reject-eyes"]["pass"] and "panicked" in by["syn-reject-eyes"]["fails"][0]
    only = P.compare(ref, cand, tmp_path / "out2", kit_only=True, prefixes=("syn-plain",))
    assert [c["case"] for c in only["cases"]] == ["syn-plain"] and only["pass"]
