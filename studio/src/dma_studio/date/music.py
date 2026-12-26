"""Implements 5:4:21h, 5:4:23a.

Background music for dates: a library of instrumental café songs generated once with ElevenLabs Music (ten songs,
one picked at random for each date), kept in `.cache/music/` with a `library.json`; each date picks one at random (seeded by the date's folder name,
so a re-render keeps its song), loops it with a crossfade to the date's length, and lays it quietly under the
dialogue, ducked further while anyone speaks.

Generate the library: python -m dma_studio.date.music generate [--count 10] [--seconds 180]
"""

from __future__ import annotations

import hashlib
import os
import json
import random
import subprocess
import sys
from pathlib import Path

import numpy as np

from ..recipe import STUDIO_ROOT

LIB = Path(os.environ["DMA_MUSIC_DIR"]) if os.environ.get("DMA_MUSIC_DIR") else STUDIO_ROOT / ".cache" / "music"  # 13:6:1b
MODEL = "music_v2_5"
BED_DB = -24.0  # the song's loudness (RMS) under the date, between lines
DUCK_DB = -7.0  # further down while someone speaks
XFADE = 3.0  # s, when a song loops

STYLES = [
    "a mellow jazz piano trio with brushed drums and upright bass, late-evening café",
    "gentle bossa nova on nylon-string guitar with soft shaker and warm bass",
    "lo-fi coffeehouse beat with a dusty Rhodes piano and vinyl crackle, relaxed tempo",
    "a light, romantic string quartet waltz, unhurried and warm",
    "a Parisian café accordion and guitar duet, slow and wistful",
    "harp and cello in a calm, cosy winter evening mood",
    "soft vibraphone and guitar jazz ballad, candlelit",
    "fingerpicked acoustic folk guitar with a little glockenspiel, snowy afternoon",
    "slow Celtic winter tune on fiddle, whistle and harp, fireside",
    "quiet small-combo swing with muted trumpet and piano, intimate bar",
]


def prompt(style: str) -> str:
    return (f"Instrumental background music for a cosy coffee shop inside an old castle library on a snowy night: "
            f"{style}. Soft, warm, low-key, no vocals, steady and even so it can sit quietly under conversation, "
            f"no sudden loud moments.")


def generate(count: int = 10, seconds: int = 180, log=print, cap_usd: float = 10.0,
             approve_over_cap: bool = False) -> list[dict]:
    """Makes the songs not yet in the library; stops before the first paid call when the planned spend passes
    `cap_usd` (5:4:10a)."""
    import httpx

    from .. import ledger
    from ..providers import PlannedCall
    from ..providers.elevenlabs import _key, config

    LIB.mkdir(parents=True, exist_ok=True)
    lib_p = LIB / "library.json"
    lib = json.loads(lib_p.read_text()) if lib_p.exists() else []
    cfg = config()
    est = round(cfg["usd_per_music_minute"] * seconds / 60, 4)
    todo = [(i, style, f"cafe_{i:02d}.mp3") for i, style in enumerate(STYLES[:count])]
    todo = [x for x in todo if not any(s["file"] == x[2] for s in lib)]
    calls = [PlannedCall("elevenlabs", MODEL, f"music/{name}", est, name, None) for _, _, name in todo]
    ledger.check_cap(calls, cap_usd, approve_over_cap)
    key = _key(cfg)
    for (i, style, name), call in zip(todo, calls):
        r = httpx.post("https://api.elevenlabs.io/v1/music", params={"output_format": "mp3_48000_192"},
                       headers={"xi-api-key": key}, timeout=600,
                       json={"prompt": prompt(style), "music_length_ms": seconds * 1000, "model_id": MODEL,
                             "force_instrumental": True})
        if r.status_code >= 300:
            raise RuntimeError(f"ElevenLabs music HTTP {r.status_code}: {r.text[:300]}")
        (LIB / name).write_bytes(r.content)
        lib.append({"file": name, "style": style, "prompt": prompt(style), "seconds": seconds, "model": MODEL,
                    "sha256": hashlib.sha256(r.content).hexdigest()})
        lib_p.write_text(json.dumps(lib, indent=1))
        ledger.record(call, "dates")
        log(f"  {name}: {style}")
    return lib


def pick(date_dir: Path, styles: tuple = ()) -> Path | None:
    """One song at random, seeded by the date's folder name; a scene's preferred styles (indexes into STYLES,
    5:4:23a) narrow the choice when any of them is in the library."""
    lib_p = LIB / "library.json"
    if not lib_p.exists():
        return None
    lib = [s for s in json.loads(lib_p.read_text()) if (LIB / s["file"]).exists()]
    if not lib:
        return None
    liked = {STYLES[i] for i in styles if 0 <= i < len(STYLES)}
    lib = [s for s in lib if s.get("style") in liked] or lib
    return LIB / random.Random(Path(date_dir).resolve().name).choice(lib)["file"]


def decode(path: Path, sr: int) -> np.ndarray:
    pcm = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", str(path), "-f", "s16le", "-ac", "1", "-ar", str(sr), "-"],
                         capture_output=True, check=True).stdout
    return np.frombuffer(pcm, "<i2").astype(np.float32) / 32768


def bed(song: np.ndarray, n: int, sr: int, speech_spans: list[tuple[float, float]]) -> np.ndarray:
    """The song looped (crossfaded) to `n` samples, levelled to BED_DB, ducked by DUCK_DB under speech, with a
    1.5 s fade-in and a 2.5 s fade-out."""
    if len(song) == 0:
        return np.zeros(n, np.float32)
    xf = min(int(XFADE * sr), len(song) // 2)  # strictly shorter than the song, so every loop adds audio
    out = song.copy()
    while len(out) < n:
        if xf == 0:
            out = np.concatenate([out, song])
            continue
        ramp = np.linspace(0, 1, xf, dtype=np.float32)
        out = np.concatenate([out[:-xf], out[-xf:] * (1 - ramp) + song[:xf] * ramp, song[xf:]])
    out = out[:n]
    rms = float(np.sqrt(np.mean(out ** 2))) or 1e-6
    out *= 10 ** (BED_DB / 20) / rms
    duck = np.zeros(n, np.float32)
    for s, e in speech_spans:
        duck[int(max(0, s - 0.15) * sr):int((e + 0.3) * sr)] = 1
    k = int(0.25 * sr)
    duck = np.convolve(duck, np.ones(k, np.float32) / k, "same")  # 250 ms glide in and out of the duck
    out *= 10 ** (DUCK_DB * duck / 20)
    fi, fo = int(1.5 * sr), int(2.5 * sr)
    out[:fi] *= np.linspace(0, 1, min(fi, n), dtype=np.float32)[: len(out[:fi])]
    out[-fo:] *= np.linspace(1, 0, min(fo, n), dtype=np.float32)[-len(out[-fo:]):]
    return out


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio date music")
    ap.add_argument("cmd", choices=["generate"])
    ap.add_argument("--count", type=int, default=10)
    ap.add_argument("--seconds", type=int, default=180)
    ap.add_argument("--cap", type=float, default=10.0, help="USD this run may plan to spend (5:4:10a)")
    ap.add_argument("--approve-over-cap", action="store_true")
    a = ap.parse_args(argv)
    generate(a.count, a.seconds, cap_usd=a.cap, approve_over_cap=a.approve_over_cap)
    return 0


if __name__ == "__main__":
    sys.exit(main())
