"""13:10:1d: the studio's operator alerts for paid generation budgets."""

import pytest

from dma_studio import alerts, ledger
from dma_studio.providers import PlannedCall


def call(usd, provider="fal"):
    return PlannedCall(provider=provider, model="m", element="e", est_usd=usd, cache_key="k", request=None)


@pytest.fixture
def posts(monkeypatch):
    sent = []

    class R:
        status_code = 200

    def post(url, json, headers, timeout):
        sent.append((url, json, headers))
        return R()

    import httpx

    monkeypatch.setattr(httpx, "post", post)
    return sent


def test_without_a_server_an_alert_is_only_logged(monkeypatch, posts):
    monkeypatch.delenv("DMA_SERVER_URL", raising=False)
    monkeypatch.delenv("DMA_WORKER_TOKEN", raising=False)
    assert alerts.alert(alerts.CAP_80, "x") is False
    assert posts == []


def test_a_worker_posts_to_the_server_with_its_token(monkeypatch, posts):
    monkeypatch.setenv("DMA_SERVER_URL", "https://example.test/")
    monkeypatch.setenv("DMA_WORKER_TOKEN", "tok")
    assert alerts.alert(alerts.CAP_REACHED, "over") is True
    url, body, headers = posts[0]
    assert url == "https://example.test/api/v1/worker/alert"
    assert body == {"kind": "generation_cap_reached", "detail": "over"}
    assert headers["authorization"] == "Bearer tok"


def test_a_failed_post_never_stops_the_run(monkeypatch):
    import httpx

    def boom(*a, **k):
        raise httpx.ConnectError("down")

    monkeypatch.setattr(httpx, "post", boom)
    monkeypatch.setenv("DMA_SERVER_URL", "https://example.test")
    monkeypatch.setenv("DMA_WORKER_TOKEN", "tok")
    assert alerts.alert(alerts.CAP_80, "x") is False


def test_caps_alert_at_80_percent_and_when_refused(monkeypatch, posts):
    monkeypatch.setenv("DMA_SERVER_URL", "https://example.test")
    monkeypatch.setenv("DMA_WORKER_TOKEN", "tok")
    ledger.check_cap([call(0.5)], 1.0, False)
    assert posts == [], "under 80% is quiet"
    ledger.check_cap([call(0.6), call(0.25, "gemini")], 1.0, False)
    assert [p[1]["kind"] for p in posts] == ["generation_cap_80"]
    assert "fal, gemini" in posts[0][1]["detail"]
    with pytest.raises(ledger.OverCap):
        ledger.check_cap([call(1.5)], 1.0, False)
    assert posts[-1][1]["kind"] == "generation_cap_reached"
    n = len(posts)
    ledger.check_cap([call(1.5)], 1.0, True)
    assert len(posts) == n, "a run the human approved over the cap is not alerted"


def test_a_scene_ceiling_alerts_too(monkeypatch, posts, tmp_path):
    monkeypatch.setenv("DMA_SERVER_URL", "https://example.test")
    monkeypatch.setenv("DMA_WORKER_TOKEN", "tok")
    monkeypatch.setattr(ledger, "LEDGER", tmp_path / "ledger.jsonl")
    ledger.record(call(7.0), "s1")
    ledger.check_scene("s1", 1.5, 10.0)
    assert posts[-1][1]["kind"] == "generation_cap_80"
    with pytest.raises(ledger.OverCap):
        ledger.check_scene("s1", 5.0, 10.0)
    assert posts[-1][1]["kind"] == "generation_cap_reached"
