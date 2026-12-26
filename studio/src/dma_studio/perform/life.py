"""Upper-face life over the speech curves: stressed syllables from the line's audio, brow raises and head
beats on them, and the cheeks and lids rising with the smile.

Implements 5:4:15l. Pure numpy (no bpy): `performance.py` finds the stresses on the host and
`blender/perform.py` keys the brows, squints and beats every frame through the face's own controls.
"""

from __future__ import annotations

import math

import numpy as np

HOP_S = 0.01  # analysis hop


def loudness_db(x: np.ndarray, sr: int, win_s: float = 0.05, hop_s: float = HOP_S) -> np.ndarray:
    """RMS loudness (dB) in `win_s` windows every `hop_s`, centred on each hop's moment."""
    hop, half = int(sr * hop_s), int(sr * win_s / 2)
    n = int(len(x) / hop) + 1
    out = np.empty(n)
    for i in range(n):
        c = i * hop
        seg = x[max(0, c - half): c + half]
        out[i] = 10 * math.log10(float(np.mean(seg ** 2)) + 1e-10) if len(seg) else -100.0
    return out


def pitch(x: np.ndarray, sr: int, hop_s: float = HOP_S, win_s: float = 0.04, fmin: float = 75.0,
          fmax: float = 400.0, voiced: float = 0.45) -> np.ndarray:
    """f0 (Hz) every `hop_s` by normalised autocorrelation over `win_s`; 0 where unvoiced (the best
    periodicity under `voiced`)."""
    hop, w = int(sr * hop_s), int(sr * win_s)
    lo, hi = int(sr / fmax), int(sr / fmin)
    n = int(len(x) / hop) + 1
    out = np.zeros(n)
    for i in range(n):
        c = i * hop
        s0 = c - w // 2
        seg = x[max(0, s0): s0 + w + hi + 1]
        if s0 < 0 or len(seg) < w + hi + 1:
            continue
        seg = seg - seg.mean()
        a = seg[:w]
        e0 = float(np.dot(a, a))
        if e0 <= 1e-9:
            continue
        r = np.array([np.dot(a, seg[L: L + w]) / math.sqrt(e0 * float(np.dot(seg[L: L + w], seg[L: L + w])) + 1e-12)
                      for L in range(lo, hi + 1)])
        k = int(np.argmax(r))
        if r[k] >= voiced:
            out[i] = sr / (lo + k)
    return out


def _smooth(v: np.ndarray, n: int) -> np.ndarray:
    if n <= 1:
        return v
    k = np.ones(n) / n
    return np.convolve(np.pad(v, (n // 2, n - 1 - n // 2), mode="edge"), k, mode="valid")


def nuclei(db: np.ndarray, min_gap: int = 12, prominence: float = 3.0, floor: float = 25.0) -> list[int]:
    """Syllable nuclei: local loudness peaks (hops) standing `prominence` dB above the lower of the dips on
    either side, within `floor` dB of the line's loudest, at least `min_gap` hops apart (the louder kept)."""
    top = float(db.max())
    peaks = [i for i in range(1, len(db) - 1) if db[i] >= db[i - 1] and db[i] > db[i + 1] and db[i] > top - floor]
    keep: list[int] = []
    for i in sorted(peaks, key=lambda i: -db[i]):
        if any(abs(i - j) < min_gap for j in keep):
            continue
        left = db[max(0, i - 40): i + 1].min()
        right = db[i: i + 41].min()
        if db[i] - max(left, right) >= prominence:
            keep.append(i)
    return sorted(keep)


def stresses(x: np.ndarray, sr: int, min_gap_s: float = 0.45, share: float = 0.45) -> list[tuple[float, float]]:
    """Stressed syllables of a line: (time s, strength 0..1). Each syllable nucleus is scored by its
    loudness and its pitch against the line's (z-scores, pitch in semitones over the voiced nuclei, the
    pitch counted 0.4 and loudness 0.6); the best `share` of the nuclei are kept, greedily by score, no two
    closer than `min_gap_s`; strength is the score scaled to 0.3 at the weakest kept and 1 at the best."""
    db = _smooth(loudness_db(x, sr), 5)
    f0 = pitch(x, sr)
    nuc = nuclei(db)
    if not nuc:
        return []
    L = np.array([db[i] for i in nuc])
    P = np.array([max(f0[max(0, i - 3): i + 4].max(), 0.0) for i in nuc])
    st = np.where(P > 0, 12 * np.log2(np.maximum(P, 1.0) / 100.0), np.nan)
    zl = (L - L.mean()) / (L.std() + 1e-9)
    v = ~np.isnan(st)
    zp = np.zeros(len(nuc))
    if v.sum() >= 2:
        zp[v] = (st[v] - st[v].mean()) / (st[v].std() + 1e-9)
    score = 0.6 * zl + 0.4 * zp
    want = max(1, int(round(share * len(nuc))))
    keep: list[int] = []
    for k in np.argsort(-score):
        if len(keep) >= want:
            break
        if all(abs(nuc[k] - nuc[j]) * HOP_S >= min_gap_s for j in keep):
            keep.append(int(k))
    keep.sort()
    s = score[keep]
    span = float(s.max() - s.min())
    return [(round(nuc[k] * HOP_S, 3), round(0.3 + 0.7 * (float(score[k] - s.min()) / span if span > 0 else 1.0), 3)) for k in keep]


def pulse(t: float, peaks: list[tuple[float, float]], lead_s: float = 0.12, hold_s: float = 0.08, fall_s: float = 0.45) -> float:
    """A rise of `lead_s` into each stress, held `hold_s` and eased off over `fall_s`, scaled by its strength
    (the largest where two overlap): brows lift as the stressed syllable starts and settle after it."""
    v = 0.0
    for t0, s in peaks:
        u = t - (t0 - lead_s)
        if u < 0 or u > lead_s + hold_s + fall_s:
            continue
        if u < lead_s:
            x = u / lead_s
            w = x * x * (3 - 2 * x)
        elif u < lead_s + hold_s:
            w = 1.0
        else:
            x = (u - lead_s - hold_s) / fall_s
            w = 1 - x * x * (3 - 2 * x)
        v = max(v, s * w)
    return v


def brow_pulse(t: float, peaks: list[tuple[float, float]]) -> float:
    """How far the brows are up at t (0..1): the stress pulse with each stress's strength squared, so the
    line's main accents lift the brows and the lesser ones barely do."""
    return pulse(t, [(t0, s * s) for t0, s in peaks])


def brow_events(peaks: list[tuple[float, float]], vary: float = 0.0, seed: int = 1, outer: float = 0.6) -> list[dict]:
    """One brow raise per stress (5:4:15l): its height (the stress's strength squared), timing, outer share and
    sides. With `vary` 0 every raise has the same shape and the outer brows a fixed share; at `vary` 1 each raise
    differs as a speaker's do (seeded, so a take repeats): its height by -25 to +15 % (the line's strongest
    kept whole), a raise within 0.6 s of the last lifts 0.6 as high (the brows don't keep re-climbing), its rise
    0.08 to 0.16 s, hold 0.04 to 0.2 s and settle 0.3 to 0.6 s, its outer share from 0.5 to 1.5 times `outer`
    (some an inner lift, some open surprise), and about one in three leads with one side (the other 0.75 to 0.9)."""
    rng = np.random.default_rng(seed)
    top = max((s for _, s in peaks), default=0.0)
    out, last = [], -9.0
    for t0, s in peaks:
        r = rng.random(8)
        amp = s * s
        e = {"t": t0, "amp": amp, "lead": 0.12, "hold": 0.08, "fall": 0.45, "outer": outer, "sides": (1.0, 1.0)}
        if vary > 0:
            k = 1.0 if s >= top else 1.0 + vary * (-0.25 + 0.4 * r[0])
            if t0 - last < 0.6:
                k *= 1.0 - 0.4 * vary
            e["amp"] = amp * k
            e["lead"] = 0.12 + vary * (-0.04 + 0.08 * r[1])
            e["hold"] = 0.08 + vary * (-0.04 + 0.16 * r[2])
            e["fall"] = 0.45 + vary * (-0.15 + 0.3 * r[3])
            e["outer"] = outer * (1.0 + vary * (-0.5 + r[4]))
            if r[5] < 0.33 * vary:
                weak = 1.0 - vary * (0.1 + 0.15 * r[6])
                e["sides"] = (1.0, weak) if r[7] < 0.5 else (weak, 1.0)
        out.append(e)
        last = t0
    return out


def brow_shape(t: float, e: dict) -> float:
    """A raise's 0..1 shape at t: eased up over its lead into the stress, held, eased off over its fall."""
    u = t - (e["t"] - e["lead"])
    if u < 0 or u > e["lead"] + e["hold"] + e["fall"]:
        return 0.0
    if u < e["lead"]:
        x = u / e["lead"]
        return x * x * (3 - 2 * x)
    if u < e["lead"] + e["hold"]:
        return 1.0
    x = (u - e["lead"] - e["hold"]) / e["fall"]
    return 1 - x * x * (3 - 2 * x)


def layer(t: float, w: dict[str, float], peaks: list[tuple[float, float]], brow_raise: float, brow_outer: float,
          smile_squint: tuple[float, float], brow_vary: float = 0.0, brow_seed: int = 1) -> dict[str, float]:
    """This frame's upper-face controls (ARKit units, before the rig's gains): brows up on the stresses (each
    raise from `brow_events`, the largest where two overlap), and each side's cheek and lower lid rising with
    that side's mouthSmile in the speech curves `w`."""
    out: dict[str, float] = {}
    if brow_raise:
        inner = outl = outr = 0.0
        for e in brow_events(peaks, brow_vary, brow_seed, brow_outer):
            v = e["amp"] * brow_shape(t, e)
            if v <= 0:
                continue
            sl, sr = e["sides"]
            inner = max(inner, v * (sl + sr) / 2)
            outl = max(outl, v * e["outer"] * sl)
            outr = max(outr, v * e["outer"] * sr)
        out["browInnerUp"] = brow_raise * inner
        out["browOuterUpLeft"], out["browOuterUpRight"] = brow_raise * outl, brow_raise * outr
    kc, ke = smile_squint
    for side in ("Left", "Right"):
        s = w.get(f"mouthSmile{side}", 0.0)
        if kc:
            out[f"cheekSquint{side}"] = kc * s
        if ke:
            out[f"eyeSquint{side}"] = ke * s
    return out


def combine(w: dict[str, float], lay: dict[str, float], raise_share: float = 0.0) -> dict[str, float]:
    """The speech curves with the upper-face layer over them: each control the larger of the two, and the
    curves' browDown eased off by the share the brows are raised (0..1; a raise and a frown do not fight)."""
    out = dict(w)
    for k, v in lay.items():
        out[k] = max(out.get(k, 0.0), v)
    if raise_share > 0:
        for k in ("browDownLeft", "browDownRight"):
            if k in out:
                out[k] *= 1.0 - min(1.0, raise_share)
    return out


def phrases(x: np.ndarray, sr: int, quiet_db: float = 35.0, min_pause_s: float = 0.2, min_len_s: float = 0.1,
            pause_db: float = 20.0) -> list[tuple[float, float]]:
    """The line's phrases (start s, end s): the line runs where it is louder than `quiet_db` under its loudest
    (joined across gaps shorter than `min_pause_s`: stops and short gaps inside a phrase), and splits at its
    pauses, where it stays `pause_db` or more under its loudest for `min_pause_s` or longer (a synthetic voice's
    pause keeps a breath of noise 30 to 35 dB down, so silence is not required)."""
    db = _smooth(loudness_db(x, sr), 5)

    def runs(mask):
        out, i = [], 0
        while i < len(mask):
            if mask[i]:
                j = i
                while j < len(mask) and mask[j]:
                    j += 1
                out.append((i, j))
                i = j
            else:
                i += 1
        return out

    spans: list[list[int]] = []
    for a, b in runs(db > db.max() - quiet_db):
        if spans and (a - spans[-1][1]) * HOP_S < min_pause_s:
            spans[-1][1] = b
        else:
            spans.append([a, b])
    out = []
    for a, b in spans:
        cuts = [(p, q) for p, q in runs(db[a:b] < db.max() - pause_db) if (q - p) * HOP_S >= min_pause_s and p > 0 and q < b - a]
        s0 = a
        for p, q in cuts:
            out.append((s0, a + p))
            s0 = a + q
        out.append((s0, b))
    return [(round(a * HOP_S, 3), round(b * HOP_S, 3)) for a, b in out if (b - a) * HOP_S >= min_len_s]


def rest_weight(t: float, spans: list[tuple[float, float]], fade_s: float = 0.2) -> float:
    """How much of the resting expression shows at t (1 while silent, 0 while speaking): it eases out over
    `fade_s` before each phrase starts and back in over `fade_s` after it ends."""
    w = 1.0
    for a, b in spans:
        if a - fade_s <= t <= b + fade_s:
            if t < a:
                x = (a - t) / fade_s
            elif t > b:
                x = (t - b) / fade_s
            else:
                x = 0.0
            w = min(w, x * x * (3 - 2 * x))
    return w


def _ease_window(t: float, t0: float, t1: float, turn_s: float) -> float:
    if t < t0 or t > t1:
        return 0.0
    x = min((t - t0) / turn_s, (t1 - t) / turn_s, 1.0)
    return x * x * (3 - 2 * x)


def head_gesture(t: float, moves: list, spans: list[tuple[float, float]], nod_deg: float = 0.0, tilt_deg: float = 0.0,
                 turn_s: float = 0.3) -> tuple[float, float, float]:
    """The head's gestures at t (5:4:15l) as (yaw deg toward the character's right, pitch deg up, roll deg toward
    her right shoulder): each authored move (t0, t1, yaw, pitch, roll) eased in and out over `turn_s`; and at each
    phrase's end a settling nod of `nod_deg` and a tilt of `tilt_deg`, alternating sides, held through the pause
    and eased off as the next phrase starts (after the line's last phrase, held 0.8 s)."""
    yaw = pitch = roll = 0.0
    for t0, t1, y, p, r in moves:
        w = _ease_window(t, t0, t1, turn_s)
        yaw, pitch, roll = yaw + y * w, pitch + p * w, roll + r * w
    for i, (_, te) in enumerate(spans):
        if nod_deg:
            pitch -= nod_deg * pulse(t, [(te + 0.05, 1.0)], lead_s=0.15, hold_s=0.05, fall_s=0.45)
        if tilt_deg:
            nxt = spans[i + 1][0] + 0.15 if i + 1 < len(spans) else te + 0.8
            roll += (tilt_deg if i % 2 == 0 else -tilt_deg) * _ease_window(t, te - 0.15, nxt, min(turn_s, (nxt - te + 0.15) / 2))
    return yaw, pitch, roll
