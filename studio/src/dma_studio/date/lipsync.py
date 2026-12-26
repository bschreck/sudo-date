"""Implements 5:4:21j: a speaking mouth follows its own line's audio, frame by frame.

How open the mouth is comes from the line's loudness at each frame's own moment (a 50 ms window centred on
it), so the mouth opens when the sound starts and shuts in the pauses; which drawing it takes comes from the
character being spoken then (ElevenLabs' character times; for a line without them its words' letters spread
evenly over each word): rounded for o, u and w, lip under the teeth for f and v, and each measured M, B and P
(5:4:19d) shut. The shapes are the take 3 viseme letters (5:4:20b) and are timed from the line's start exactly
as its audio is placed in the mix (5:4:21e), so neither can lead or drift from the other.
"""

from __future__ import annotations

import numpy as np

FPS = 30
WINDOW = 0.05  # s of audio heard for one frame, centred on it
SILENT_DB = 24.0  # below the line's loud level by this much, or under FLOOR_DB, the mouth is shut
FLOOR_DB = -48.0
RANGE_DB = 16.0  # from shut to fully open
ROUND = set("ouwOUW")
LIP_TEETH = set("fvFV")


def levels(x: np.ndarray, sr: int, n: int, fps: int = FPS) -> np.ndarray:
    """dBFS of `x` around each of `n` frame moments i/fps."""
    h = int(WINDOW * sr / 2)
    out = np.full(n, -120.0)
    for i in range(n):
        c = int(round(i * sr / fps))
        seg = x[max(0, c - h):c + h]
        if len(seg):
            out[i] = 20 * np.log10(float(np.sqrt(np.mean(seg.astype(np.float64) ** 2))) + 1e-9)
    return out


def openness(db: np.ndarray) -> np.ndarray:
    """0 shut .. 1 wide, relative to the line's own loud level."""
    if not len(db):
        return db
    loud = float(np.percentile(db, 95))
    shut = max(loud - SILENT_DB, FLOOR_DB)
    return np.clip((db - shut) / RANGE_DB, 0.0, 1.0)


def chars_from_words(words: list) -> list[tuple[str, float, float]]:
    """Letters spread evenly over each word's time, for a line with word times only (Chatterbox, Whisper)."""
    out = []
    for w, s, e in words:
        k = max(1, len(w))
        out += [(c, s + (e - s) * j / k, s + (e - s) * (j + 1) / k) for j, c in enumerate(w)]
    return out


def char_at(chars: list, t: float) -> str:
    for c, s, e in chars:
        if s - 0.02 <= t <= e + 0.02 and c.isalpha():
            return c
    return ""


def shapes(x: np.ndarray, sr: int, chars: list, bilabials: list, start: float, fps: int = FPS) -> list[tuple[float, str]]:
    """One viseme letter per frame of the line (frame i at `start + i/fps`), from its audio `x`."""
    n = int(np.ceil(len(x) / sr * fps))
    op = openness(levels(x, sr, n, fps))
    voiced = np.nonzero(op > 0)[0]
    first, last = (int(voiced[0]), int(voiced[-1])) if len(voiced) else (n, -1)
    out = []
    for i in range(n):
        t, o = i / fps, float(op[i])
        c = char_at(chars, t)
        if any(abs(t - b) <= 0.5 / fps + 1e-6 for b in bilabials):
            s = "A"
        elif o <= 0:
            s = "A" if first < i < last else "X"  # lips together in a pause, the resting smile before and after
        elif c in LIP_TEETH and o < 0.7:
            s = "G"
        elif c in ROUND:
            s = "E" if o > 0.5 else "F"
        elif o > 0.62:
            s = "D"
        elif o > 0.32:
            s = "C"
        else:
            s = "B"
        out.append((start + t, s))
    # hold a shape at least two frames (no single-frame flicker), but never drop a shut mouth: A, or X in silence
    for i in range(1, len(out) - 1):
        if out[i][1] != out[i - 1][1] and out[i][1] != out[i + 1][1] and out[i][1] not in "AX":
            out[i] = (out[i][0], out[i - 1][1] if out[i - 1][1] not in "AX" else out[i + 1][1])
    return out


OPEN = {"X": 0.0, "A": 0.0, "B": 0.3, "G": 0.3, "F": 0.4, "C": 0.6, "H": 0.6, "E": 0.8, "D": 1.0}  # how open each drawing is
