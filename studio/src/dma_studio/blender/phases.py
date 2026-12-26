"""The phases of a sip read off a motion clip (5:4:17l): when the hand reaches, takes hold, lifts, arrives at the
mouth, leaves it, sets the cup down and lets go, from the clip's own wrist height, wrist-to-lip distance and hand
speed. No Blender here, so it is tested on its own.

A retargeted clip keeps its source's timing and arcs but not its distances (another body's proportions), so the
thresholds are relative to the clip's own range: the mouth phase is where the hand stays nearest the lips, the
table phase where it stays lowest.
"""

from __future__ import annotations

from dataclasses import dataclass


class ClipPhaseError(ValueError):
    """The clip cannot drive a sip: it has none, or it starts or ends in the middle of one."""


@dataclass(frozen=True)
class SipPhases:
    reach: float  # s, the hand sets off for the cup (equal to grasp when the clip opens with the hands on it)
    grasp: float  # the hand has hold of the cup on the table
    lift: float  # the cup leaves the table
    mouth_in: float  # the rim arrives at the lips
    mouth_out: float  # ... and leaves them
    down: float  # the cup is back on the table
    release: float  # the hand lets go

    def as_dict(self) -> dict[str, float]:
        return {k: round(v, 3) for k, v in self.__dict__.items()}


def _runs(flags: list[bool]) -> list[tuple[int, int]]:
    out, i, n = [], 0, len(flags)
    while i < n:
        if flags[i]:
            j = i
            while j + 1 < n and flags[j + 1]:
                j += 1
            out.append((i, j))
            i = j + 1
        else:
            i += 1
    return out


def sip_phases(t: list[float], height: list[float], mouth: list[float], speed: list[float], *,
               low: float = 0.03, near: float = 0.15, still: float = 0.12, min_range: float = 0.08,
               min_mouth_s: float = 0.4, settle_s: float = 0.3) -> SipPhases:
    """`height` is the wrist above the table top, `mouth` the wrist-to-lip distance (both m) and `speed` the
    wrist speed (m/s), one per frame at times `t`. `low` is the table band above the clip's lowest wrist,
    `near` the share of the clip's wrist-to-lip range counted as at the mouth."""
    n = len(t)
    if n < 3 or not (len(height) == len(mouth) == len(speed) == n):
        raise ClipPhaseError("a sip needs at least three frames of wrist height, distance and speed")
    d_lo, d_hi = min(mouth), max(mouth)
    if d_hi - d_lo < min_range:
        raise ClipPhaseError(f"the hand's distance to the lips varies by only {(d_hi - d_lo) * 100:.0f} cm: "
                             "no lift to the mouth in this clip")
    h_lo = min(height)
    at_table = [h <= h_lo + low for h in height]
    at_mouth = [d <= d_lo + near * (d_hi - d_lo) for d in mouth]
    runs = [r for r in _runs(at_mouth) if t[r[1]] - t[r[0]] >= min_mouth_s]
    if not runs:
        raise ClipPhaseError(f"the hand never stays at the mouth for {min_mouth_s:.1f} s: no sip in this clip")
    m0, m1 = max(runs, key=lambda r: r[1] - r[0])
    rest_rule = "a clip for a sip needs rest, then the action, then rest"
    if not any(at_table[:m0]) or m0 == 0:
        raise ClipPhaseError(f"the clip starts mid-action: the cup is off the table from its first frame "
                             f"(it reaches the mouth at {t[m0]:.2f} s with no rest before); {rest_rule}")
    if not any(at_table[m1 + 1:]) or m1 == n - 1:
        raise ClipPhaseError(f"the clip ends mid-action: the cup never comes back down to the table after "
                             f"leaving the mouth at {t[m1]:.2f} s; {rest_rule}")
    lift = max(i for i in range(m0) if at_table[i])
    g0 = lift
    while g0 > 0 and at_table[g0 - 1]:
        g0 -= 1
    grasp = next((i for i in range(g0, lift + 1) if speed[i] < still), lift)
    reach = g0
    while reach > 0 and speed[reach - 1] >= still:
        reach -= 1
    reach = min(reach, grasp)
    down = next(i for i in range(m1 + 1, n) if at_table[i])
    settled = next((i for i in range(down, n) if speed[i] < still), down)
    leave = next((i for i in range(settled + 1, n) if not at_table[i] or speed[i] > 1.5 * still), None)
    if leave is not None:
        release = leave
    else:  # the hands stay round the cup to the end: let go once it has settled
        release = next((i for i in range(settled, n) if t[i] >= t[settled] + settle_s), n - 1)
    return SipPhases(reach=t[reach], grasp=t[grasp], lift=t[lift], mouth_in=t[m0], mouth_out=t[m1],
                     down=t[down], release=t[release])
