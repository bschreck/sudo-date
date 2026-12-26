"""Implements 13:14:8d: the values `dma-film`'s ports are checked against, written by the Python functions they
replace for fixed inputs: `life` (noise, drift, breathing, emphasis, nods, settling, the whole motion), `lipsync`
(levels, openness, the mouth shapes), `take2.stresses` and `voice.bilabial_times`, all on one made-up line of
audio (`line.wav`, a voice-like buzz in syllables with pauses and a breathy edge, seeded).

Run: python -m dma_studio.film.fixtures crates/dma-film/tests/fixtures
"""

from __future__ import annotations

import argparse
import json
import math
import sys
import wave
from pathlib import Path

import numpy as np

SR = 48000
TEXT = "Maybe a bubble pops, mom. Philip hums by the lamb."
# (word, start, end) in seconds, as an aligner would give them
WORDS = [("Maybe", 0.10, 0.42), ("a", 0.42, 0.50), ("bubble", 0.50, 0.86), ("pops", 0.86, 1.18), ("mom", 1.18, 1.50),
         ("Philip", 1.85, 2.22), ("hums", 2.22, 2.50), ("by", 2.50, 2.66), ("the", 2.66, 2.76), ("lamb", 2.76, 3.10)]


def line(seconds: float = 3.4) -> np.ndarray:
    """A voice-like line: a 140 Hz buzz with harmonics, shaped into syllables, shut for each M, B and P (a dip
    in the highs while the low hum holds), a pause between the sentences, a little seeded breath noise."""
    rng = np.random.default_rng(7)
    n = int(seconds * SR)
    t = np.arange(n) / SR
    buzz = sum(np.sin(2 * math.pi * 140 * k * t + k) / k for k in range(1, 30))
    env = np.zeros(n)
    for w, s, e in WORDS:
        k = max(1, len(w) // 2)
        for j in range(k):
            a, b = s + (e - s) * j / k, s + (e - s) * (j + 1) / k
            m = (t >= a) & (t < b)
            env[m] = np.maximum(env[m], np.sin(math.pi * (t[m] - a) / (b - a)) ** 0.6 * (0.6 + 0.4 * ((j + len(w)) % 3 == 0)))
    hiss = rng.normal(0, 1, n)
    lows = np.convolve(buzz, np.ones(40) / 40, "same")
    from dma_studio.perform.voice import bilabial_letters

    shut = np.zeros(n, bool)
    for wi, w, _, pos in bilabial_letters(TEXT):
        _, s, e = WORDS[wi]
        c = s + pos * (e - s)
        shut |= (t > c - 0.03) & (t < c + 0.03)
    x = np.where(shut, 0.5 * lows, buzz + 0.15 * hiss) * env
    return 0.25 * x / np.abs(x).max()


def write(out: Path) -> None:
    from dma_studio.date import life as L
    from dma_studio.date import lipsync as Ls
    from dma_studio.perform.speech import read_wav
    from dma_studio.perform.voice import bilabial_times, write_wav
    from dma_studio.styletest import take2 as T

    out.mkdir(parents=True, exist_ok=True)
    wav = write_wav(out / "line.wav", line())
    x, sr = read_wav(wav)
    life = L.Life(seed=123456, hz=0.231, phase=0.37)
    emph = [(1.0, 0.9), (1.85, 0.6), (4.2, 1.0)]
    nods = L.thin([2.0, 3.1, 4.9, 7.5, 8.0], L.NOD_GAP)
    ts = [round(0.137 * k, 6) for k in range(120)]
    lf = {
        "life": {"seed": life.seed, "hz": life.hz, "phase": life.phase}, "emph": emph, "nods": nods,
        "noise": [[v, L.noise(v, 99)] for v in (0.0, 0.25, 1.7, 3.5, 12.9, 140.3)],
        "drift": [[t, L.drift(t, 17, 0.12)] for t in ts],
        "breath": [[t, L.breath(t, life)] for t in ts],
        "reach": [[h, L.reach(h), L.chest(h)] for h in (-10.0, 0.0, 30.0, 60.0, 470.0)],
        "settle": [[s, L.settle(s)] for s in (-0.1, 0.0, 0.05, 0.09, 0.4, 1.2)],
        "motion": [[t, *(lambda m: [m.lean, m.lift, m.head_tilt, m.head_drop])(
            L.motion(t, life, 0.5 + 0.5 * math.sin(t), 1.6 * math.cos(t / 3), (0.3, -0.4), 0.7, emph, nods,
                     (t % 1.3) - 0.2))] for t in ts],
    }
    (out / "life.json").write_text(json.dumps(lf, indent=0))
    chars = Ls.chars_from_words(WORDS)
    bil = bilabial_times(np.asarray(x, np.float64), sr, TEXT, WORDS)
    n = int(np.ceil(len(x) / sr * Ls.FPS))
    db = Ls.levels(x, sr, n)
    ls = {
        "text": TEXT, "words": WORDS, "levels": db.tolist(), "openness": Ls.openness(db).tolist(),
        "bilabials": bil,
        "shapes": "".join(s for _, s in Ls.shapes(x, sr, chars, [b[0] for b in bil], 2.0)),
        "stresses": T.stresses(wav, 2.0),
    }
    (out / "lipsync.json").write_text(json.dumps(ls, indent=0))


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="dma_studio.film.fixtures", description=__doc__.splitlines()[0])
    ap.add_argument("out", type=Path)
    a = ap.parse_args(argv)
    write(a.out)
    with wave.open(str(a.out / "line.wav")) as w:
        print(f"wrote {a.out}: line.wav {w.getnframes() / w.getframerate():.2f} s, life.json, lipsync.json")
    return 0


if __name__ == "__main__":
    sys.exit(main())
