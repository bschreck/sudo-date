"""Implements 5:4:21k: how a seated character moves when nothing in the script moves it.

Nothing here slides the figure. `motion` gives, for one character at one time, how far its torso leans and lifts
(the compositor bends the figure from its table line up, `render.place`) and how its head tips and dips on its
neck. Every curve is a smooth function of time alone, because frames are drawn in any order by separate processes:
breathing with its own rate and a wandering phase, weight shifts every several seconds, layered noise, a dip of the
head on stressed syllables while speaking, and less of all of it while listening.
"""

from __future__ import annotations

import math
import random
from dataclasses import dataclass

REACH = 60.0  # screen px above the table line over which the figure stays put (hands and mugs stand on the table)
CHEST = 220.0  # screen px of bend above which a breath lifts everything alike (the head rides, it does not stretch)

BREATH_HZ = (0.215, 0.262)  # left seat, right seat: never the same, both slow
BREATH_LIFT = 0.0033  # 0.5 px at the shoulders, 0.7 px at the top of the head
INHALE = 0.4  # share of a breath spent breathing in
SWAY_DEG, HEAD_SWAY_DEG = 0.22, 0.4  # layered noise on the torso and on the head
SHIFT_EVERY = (5.0, 11.0)  # s between weight shifts
SHIFT_TAKES = (0.9, 1.5)  # s a weight shift takes
SHIFT_DEG, SHIFT_HEAD_DEG = 0.55, 1.2
EMPH_GAP = 0.8  # s between the stressed syllables that move the head
EMPH_UP, EMPH_DOWN, EMPH_LEAD = 0.16, 0.38, 0.1
EMPH_DROP, EMPH_TIP, EMPH_LEAN, EMPH_LIFT = 1.4, 1.1, 0.3, -0.0022
NOD_UP, NOD_DOWN, NOD_GAP = 0.22, 0.42, 2.5
NOD_DROP, NOD_TIP = 3.2, 2.0
SETTLE_LIFT, SETTLE_TAU = -0.008, 0.09
LISTEN = 0.5  # share of the speaker's noise a listener keeps


def ease(u: float) -> float:
    u = min(max(u, 0.0), 1.0)
    return u * u * (3 - 2 * u)


def bump(u: float, up: float, down: float) -> float:
    """0 to 1 over `up` seconds and back over `down`, eased both ways."""
    if u <= 0 or u >= up + down:
        return 0.0
    return ease(u / up) if u < up else 1 - ease((u - up) / down)


def _slope(seed: int, i: int) -> float:
    x = (i * 0x9E3779B1 + seed * 0x85EBCA77 + 0x165667B1) & 0xFFFFFFFF
    x ^= x >> 15
    x = (x * 0x2C1B3C6D) & 0xFFFFFFFF
    x ^= x >> 12
    x = (x * 0x297A2D39) & 0xFFFFFFFF
    x ^= x >> 15
    return x / 0x7FFFFFFF - 1.0


def noise(x: float, seed: int) -> float:
    """Gradient noise in about -1..1: zero at whole numbers with a random slope there, twice differentiable."""
    i = math.floor(x)
    f = x - i
    u = f * f * f * (f * (f * 6 - 15) + 10)
    return 2 * ((1 - u) * _slope(seed, i) * f + u * _slope(seed, i + 1) * (f - 1))


def drift(t: float, seed: int, hz: float) -> float:
    """Three octaves of noise, the slowest the largest."""
    return (0.62 * noise(t * hz, seed) + 0.28 * noise(t * hz * 2.17 + 31.4, seed + 1)
            + 0.10 * noise(t * hz * 4.6 + 7.7, seed + 2))


def reach(h: float) -> float:
    """How far a point `h` px above the table line follows a lean of the torso: nothing at the table, all of it above."""
    return h - REACH * math.tanh(h / REACH) if h > 0 else 0.0


def chest(h: float) -> float:
    """How far a point `h` px above the table line follows a breath."""
    return CHEST * math.tanh(reach(h) / CHEST)


@dataclass
class Life:
    """One character's own rhythm, drawn once per date (`plan`)."""
    seed: int = 0
    hz: float = 0.24  # breaths a second
    phase: float = 0.0  # in breaths


def plan(slot: int, rng: random.Random) -> Life:
    return Life(rng.randrange(1 << 30), BREATH_HZ[slot % 2] * rng.uniform(0.96, 1.04), rng.random())


def shifts(seconds: float, rng: random.Random) -> list:
    """Weight shifts: (time, (torso lean, head tilt)) keys, each new rest eased into and then held."""
    keys = [(0.0, (0.0, 0.0))]
    t = rng.uniform(1.5, 6.0)
    while t < seconds:
        prev = keys[-1][1]
        lean = rng.uniform(-SHIFT_DEG, SHIFT_DEG)
        if abs(lean - prev[0]) < 0.3:  # a shift too small to see becomes one the other way
            lean = prev[0] - math.copysign(0.45, prev[0] or 1.0)
        new = (lean, rng.uniform(-SHIFT_HEAD_DEG, SHIFT_HEAD_DEG))
        keys += [(t, prev), (t + rng.uniform(*SHIFT_TAKES), new)]
        t += rng.uniform(*SHIFT_EVERY)
    return keys


def emphases(stresses: list, rng: random.Random) -> list:
    """The stressed syllables of one line that move the head: the first, then each at least `EMPH_GAP` later."""
    out = []
    for s in stresses:
        if not out or s - out[-1][0] >= EMPH_GAP:
            out.append((s, rng.uniform(0.55, 1.0)))
    return out


def thin(times: list, gap: float = NOD_GAP) -> list:
    out = []
    for s in sorted(times):
        if not out or s - out[-1] >= gap:
            out.append(s)
    return out


def breath(t: float, life: Life) -> float:
    """-1 (breathed out) to 1 (breathed in): in over `INHALE` of the breath, out over the rest, no two the same length."""
    u = (life.hz * t + life.phase + 0.5 * drift(t, life.seed + 10, 0.05)) % 1.0
    wave = -math.cos(math.pi * u / INHALE) if u < INHALE else math.cos(math.pi * (u - INHALE) / (1 - INHALE))
    return wave * (1 + 0.25 * drift(t, life.seed + 20, 0.04))


def emphasis(t: float, emph: list) -> float:
    return max((w * bump(t - s + EMPH_LEAD, EMPH_UP, EMPH_DOWN) for s, w in emph), default=0.0)


def nod(t: float, times: list) -> float:
    """A listener's nod: down quicker than it comes back (5:4:17f), eased."""
    return max((bump(t - s, NOD_UP, NOD_DOWN) for s in times), default=0.0)


def settle(since: float) -> float:
    """One sink after a pose change, 0..1, peaking `SETTLE_TAU` after it and gone without ringing."""
    if since <= 0 or since > 1.0:
        return 0.0
    u = since / SETTLE_TAU
    return u * math.exp(1 - u)


@dataclass
class Motion:
    lean: float  # degrees the torso leans toward the partner
    lift: float  # px a point rises per px of `chest`
    head_tilt: float  # degrees the head tips toward the partner, on its neck
    head_drop: float  # screen px the head dips


def motion(t: float, life: Life, talk: float, lean: float, shift: tuple, tilt: float, emph: list, nods: list,
           since: float) -> Motion:
    """`talk` is 1 while speaking and 0 while listening (eased between); `lean` the line's lean-in, `shift` the
    weight shift's (lean, head tilt), `tilt` the line's own head tilt; `since` the seconds since a pose change."""
    live = LISTEN + (1 - LISTEN) * talk
    e, n = emphasis(t, emph), nod(t, nods)
    return Motion(
        lean=lean + shift[0] + SWAY_DEG * live * drift(t, life.seed + 30, 0.12) + EMPH_LEAN * e,
        lift=BREATH_LIFT * breath(t, life) + EMPH_LIFT * e + SETTLE_LIFT * settle(since),
        head_tilt=tilt + shift[1] + HEAD_SWAY_DEG * live * drift(t, life.seed + 40, 0.1) + EMPH_TIP * e + NOD_TIP * n,
        head_drop=EMPH_DROP * e + NOD_DROP * n,
    )
