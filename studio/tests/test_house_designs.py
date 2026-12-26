"""Implements 13:18:1b — the house agents' designs come from the kit builder's own design step, under their cap."""

from pathlib import Path

import pytest

from dma_studio.house import designs as D
from dma_studio.kit import build as K


def test_every_persona_is_drawn_with_the_kit_design_prompt():
    ps = D.personas()
    assert len(ps) == 10
    for p in ps:
        text = D.prompt(p["character"])
        assert text.startswith("Draw one original character")
        assert K.STYLE in text and K.ADULT in text
        assert p["character"] in text
        assert (D.REPO / "crates/dma-server/house/designs" / p["design"]).exists(), p["design"]


def test_spend_past_the_cap_is_refused(tmp_path, monkeypatch):
    ledger = tmp_path / "ledger.jsonl"
    monkeypatch.setattr(K, "LEDGER", ledger)
    for k in range(int(D.CAP_USD / K.NB_USD)):
        D._book(f"x{k}", K.NB_USD)
    with pytest.raises(RuntimeError, match="cap"):
        D._book("one-more", K.NB_USD)


def test_the_contact_sheet_lays_out_every_design(tmp_path):
    out = D.sheet(D.REPO / "crates/dma-server/house/designs", tmp_path / "sheet.jpg")
    assert out.exists() and out.stat().st_size > 50_000
