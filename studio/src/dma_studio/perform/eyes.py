"""The eye layer over the speech curves: blink timing and shape, saccadic darts, glances, and the speech nod.

Implements 5:4:15c, 5:4:15i. Pure Python (no bpy): `blender/perform.py` turns these into the face's own
eyeBlink and eyeLook controls and the head bone's turn every frame.
"""

from __future__ import annotations

import math
import random


def blink_times(duration: float, per_minute: float, phrase: list[float], seed: int, gap: float = 1.6) -> list[float]:
    """Blink onsets (s) in a shot: one at each phrase boundary, then spontaneous blinks only as far as the shot's
    total reaches `per_minute` (rounded), each placed at random at least `gap` s from every other blink and
    clear of the shot's first and last 0.3 s."""
    times = sorted(t for t in phrase if 0 <= t < duration)
    want = max(0, round(per_minute * duration / 60.0) - len(times))
    rng = random.Random(seed)
    for _ in range(want):
        for _try in range(200):
            t = rng.uniform(0.3, max(0.3, duration - 0.3 - 0.28))
            if all(abs(t - u) >= gap for u in times):
                times.append(t)
                break
    return sorted(times)


def blink_value(t: float, onsets: list[float], length: float = 0.28) -> float:
    """How closed the lids are at t (0 open, 1 shut): each blink closes in 30 % of its length (an ease in), holds
    shut for 10 % and opens over the remaining 60 % (an ease out), as a real blink closes quicker than it opens."""
    v = 0.0
    for t0 in onsets:
        u = (t - t0) / length
        if 0 <= u < 1:
            if u < 0.3:
                x = u / 0.3
                w = x * x * (3 - 2 * x)
            elif u < 0.4:
                w = 1.0
            else:
                x = (u - 0.4) / 0.6
                w = 1 - x * x * (3 - 2 * x)
            v = max(v, w)
    return v


def darts(duration: float, per_s: float, deg: float, seed: int) -> list[tuple[float, float, float]]:
    """Saccades about the gaze target: (onset s, yaw deg, pitch deg) fixations, each held until the next; the
    holds are exponential with mean 1/per_s (at least 0.25 s), the offsets uniform within a disc of `deg`,
    every other one returning near the target itself."""
    rng = random.Random(seed * 7919 + 17)
    out = [(0.0, 0.0, 0.0)]
    if per_s <= 0 or deg <= 0:
        return out
    t, k = 0.0, 0
    while True:
        t += max(0.25, rng.expovariate(per_s))
        if t >= duration:
            return out
        k += 1
        r = deg * math.sqrt(rng.random()) * (1.0 if k % 2 else 0.35)
        a = rng.uniform(0, math.tau)
        out.append((t, r * math.cos(a), 0.6 * r * math.sin(a)))  # eyes dart wider than they dart up and down


def dart_offset(t: float, fix: list[tuple[float, float, float]], move_s: float = 0.04) -> tuple[float, float]:
    """The dart offset (yaw, pitch deg) at t: a saccade moves from one fixation to the next in `move_s`."""
    yaw, pitch = fix[0][1], fix[0][2]
    for (t0, y0, p0), (t1, y1, p1) in zip(fix, fix[1:]):
        if t >= t1:
            yaw, pitch = y1, p1
            continue
        u = min(1.0, max(0.0, (t - t1 + move_s) / move_s))
        yaw, pitch = y0 + (y1 - y0) * u, p0 + (p1 - p0) * u
        break
    return yaw, pitch


def glance(t: float, glances: list[tuple[float, float, float, float]], turn_s: float = 0.18) -> tuple[float, float]:
    """The glance offset (yaw deg toward the character's right, pitch deg up) at t: each glance eases away from
    the target over `turn_s` from its start and back over `turn_s` before its end."""
    yaw = pitch = 0.0
    for t0, t1, y, p in glances:
        if t0 <= t <= t1:
            x = min((t - t0) / turn_s, (t1 - t) / turn_s, 1.0)
            w = x * x * (3 - 2 * x)
            yaw += y * w
            pitch += p * w
    return yaw, pitch


def phrase_envelope(values: list[float], fps: float, window_s: float = 0.4, lag_s: float = 0.08) -> list[float]:
    """A phrase-level emphasis curve from a per-frame speech signal (e.g. jawOpen): smoothed over `window_s`
    (a box filter, so syllables do not bob the head), delayed by `lag_s` (the head follows the voice), and
    scaled to 0..1."""
    n = len(values)
    h = max(1, int(round(window_s * fps / 2)))
    sm = [sum(values[max(0, i - h): i + h + 1]) / len(values[max(0, i - h): i + h + 1]) for i in range(n)]
    lag = int(round(lag_s * fps))
    sm = [sm[max(0, i - lag)] for i in range(n)]
    top = max(sm) if sm else 0.0
    return [v / top for v in sm] if top > 0 else sm


def triangle_darts(duration: float, points: list[tuple[float, float]], hold_s: tuple[float, float] = (0.35, 0.9),
                   mouth_every: int = 3, jitter_deg: float = 0.25, seed: int = 1) -> list[tuple[float, float, float]]:
    """Saccades over a listener's face (5:4:15i): fixations (onset s, yaw deg, pitch deg) that alternate
    between the listener's two eyes (`points[0]`, `points[1]`, offsets from the gaze target) and drop to the
    mouth (`points[2]`) every `mouth_every`-th move before returning to an eye; each held a uniform time in
    `hold_s`, with a little jitter so no two looks land on the same spot."""
    rng = random.Random(seed * 7919 + 29)
    eyes_ = [points[0], points[1]]
    mouth = points[2] if len(points) > 2 else None
    k = rng.randrange(2)
    t, n = 0.0, 0
    out: list[tuple[float, float, float]] = []
    while t < duration:
        if mouth is not None and n and mouth_every and n % mouth_every == 0:
            y, p = mouth
        else:
            y, p = eyes_[k]
            k = 1 - k
        out.append((round(t, 4), y + rng.uniform(-jitter_deg, jitter_deg), p + rng.uniform(-jitter_deg, jitter_deg)))
        t += rng.uniform(*hold_s)
        n += 1
    out[0] = (0.0, out[0][1], out[0][2])
    return out
