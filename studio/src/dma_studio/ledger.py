"""Spend ledger and per-run cap.

Implements 5:4:10, 5:4:10a; 13:10:1d (the operator hears when a cap is nearly or fully spent).
"""

from __future__ import annotations

import json
from datetime import datetime, timezone

from . import alerts
from .providers import PlannedCall
from .recipe import STUDIO_ROOT

LEDGER = STUDIO_ROOT / "ledger.jsonl"


class OverCap(RuntimeError):
    pass


def check_cap(calls: list[PlannedCall], cap_usd: float, approve_over_cap: bool, recipe=None) -> float:
    total = round(sum(c.est_usd for c in calls), 4)
    providers = [c.provider for c in calls]
    if total > cap_usd and not approve_over_cap:
        alerts.alert(alerts.CAP_REACHED, f"a run was refused: planned {total:.2f} USD is over its {cap_usd:.2f} USD cap "
                                         f"({', '.join(sorted(set(providers)))}).")
        raise OverCap(f"planned spend {total:.2f} USD exceeds cap {cap_usd:.2f} USD; rerun with --approve-over-cap after the human approves")
    alerts.check_budget(total, cap_usd, "a run's planned spend", providers)
    if recipe is not None:
        check_scene(recipe.scene_id, total, recipe.budget.scene_usd)
    return total


def check_scene(scene: str, planned_usd: float, ceiling_usd: float | None) -> None:
    """The scene ceiling (`budget.scene_usd`) is never passed by a flag: only the human raises it in the recipe."""
    if ceiling_usd is None or planned_usd <= 0:
        return
    spent = total_spent(scene)
    if spent + planned_usd > ceiling_usd + 1e-9:
        alerts.alert(alerts.CAP_REACHED, f"scene {scene} was refused: spent {spent:.2f} + planned {planned_usd:.2f} USD "
                                         f"is over its {ceiling_usd:.2f} USD ceiling.")
        raise OverCap(f"scene {scene}: spent {spent:.2f} + planned {planned_usd:.2f} USD exceeds the scene ceiling {ceiling_usd:.2f} USD")
    alerts.check_budget(spent + planned_usd, ceiling_usd, f"scene {scene}'s spend", [])


def record(call: PlannedCall, scene: str) -> None:
    entry = {
        "at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
        "scene": scene,
        "provider": call.provider,
        "model": call.model,
        "element": call.element,
        "est_usd": call.est_usd,
        "cache_key": call.cache_key,
    }
    # Several executors may record at once: one locked append per entry.
    import fcntl

    with LEDGER.open("a") as f:
        fcntl.flock(f, fcntl.LOCK_EX)
        f.write(json.dumps(entry, sort_keys=True) + "\n")
        f.flush()
        fcntl.flock(f, fcntl.LOCK_UN)


def total_spent(scene: str | None = None) -> float:
    if not LEDGER.exists():
        return 0.0
    rows = [json.loads(l) for l in LEDGER.read_text().splitlines() if l.strip()]
    return round(sum(r["est_usd"] for r in rows if scene is None or r["scene"] == scene), 4)
