"""Operator alerts from the studio.

Implements 13:10:1d: a paid generation budget nearly or fully spent is posted to the server's
`POST /api/v1/worker/alert` with the worker token, and the server emails the operator at most once a day per
kind. Outside a worker (no `DMA_SERVER_URL` and `DMA_WORKER_TOKEN`) the alert is only logged. Never raises.
"""

from __future__ import annotations

import logging
import os

log = logging.getLogger(__name__)

CAP_80 = "generation_cap_80"
CAP_REACHED = "generation_cap_reached"


def alert(kind: str, detail: str) -> bool:
    """Posts one alert; True when the server took it."""
    log.warning("operator alert %s: %s", kind, detail)
    url, token = os.environ.get("DMA_SERVER_URL"), os.environ.get("DMA_WORKER_TOKEN")
    if not url or not token:
        return False
    try:
        import httpx

        r = httpx.post(f"{url.rstrip('/')}/api/v1/worker/alert", json={"kind": kind, "detail": detail[:1000]},
                       headers={"authorization": f"Bearer {token}"}, timeout=10)
        return r.status_code == 200
    except Exception as e:  # an alert never stops the run
        log.warning("could not post the alert: %s", e)
        return False


def check_budget(spent_usd: float, cap_usd: float | None, what: str, providers: list[str]) -> None:
    """Alerts at 80% of a cap (13:10:1d); the refusal itself is alerted by the caller."""
    if not cap_usd or cap_usd <= 0:
        return
    if spent_usd >= 0.8 * cap_usd and spent_usd <= cap_usd:
        names = ", ".join(sorted(set(providers))) or "paid generation"
        alert(CAP_80, f"{what}: {spent_usd:.2f} of {cap_usd:.2f} USD ({spent_usd / cap_usd:.0%}) planned on {names}.")
