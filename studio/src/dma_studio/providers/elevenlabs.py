"""ElevenLabs text-to-speech and text-to-dialogue with character timestamps, called directly with the human's own key.

Implements 5:4:21c (date voices), 5:4:21i (a stretch voiced as one dialogue, no context fields), 5:4:21j (character
times for the mouths), 7:2:1a (timestamps for lip sync), 7:2:2b (audio tags voiced, never timed as words). The key
is read from GCP Secret Manager (`providers.toml` `[elevenlabs]`) and held in memory only.
"""

from __future__ import annotations

import base64
import re
import subprocess
import tempfile
import tomllib
from pathlib import Path
from typing import Any

import httpx
import numpy as np

from ..recipe import STUDIO_ROOT
from .secrets import secret


def config() -> dict[str, Any]:
    return tomllib.loads((STUDIO_ROOT / "providers.toml").read_text())["elevenlabs"]


def _key(cfg: dict[str, Any]) -> str:
    import os

    return os.environ.get("ELEVENLABS_API_KEY") or secret(cfg["secret"], cfg["gcp_project"])


def voices() -> list[dict[str, Any]]:
    """The voices this key can use (id, name, labels), for casting."""
    cfg = config()
    r = httpx.get("https://api.elevenlabs.io/v2/voices", params={"page_size": 100},
                  headers={"xi-api-key": _key(cfg)}, timeout=60)
    r.raise_for_status()
    return [{"voice_id": v["voice_id"], "name": v["name"], "labels": v.get("labels", {}),
             "category": v.get("category")} for v in r.json().get("voices", [])]


def spoken_chars(al: dict[str, Any], lo: int = 0, hi: int | None = None,
                 t0: float = 0.0) -> list[tuple[str, float, float]]:
    """The alignment's characters `lo:hi` outside audio tags, with start and end times (s) measured from `t0`."""
    chars, st, en = al["characters"], al["character_start_times_seconds"], al["character_end_times_seconds"]
    hi = len(chars) if hi is None else hi
    out, depth = [], 0
    for c, a, b in zip(chars[lo:hi], st[lo:hi], en[lo:hi]):
        if c == "[":
            depth += 1
            continue
        if c == "]":
            depth = max(0, depth - 1)
            continue
        if not depth:
            out.append((c, round(float(a) - t0, 4), round(float(b) - t0, 4)))
    return out


def words_from_alignment(al: dict[str, Any]) -> tuple[str, list[tuple[str, float, float]]]:
    """The spoken text (audio tags removed) and its words with start and end times (s), from the response's
    character alignment; the text's words are exactly those `voice.bilabial_letters` counts."""
    chars, st, en = al["characters"], al["character_start_times_seconds"], al["character_end_times_seconds"]
    keep, s_t, e_t, depth = [], [], [], 0
    for c, a, b in zip(chars, st, en):
        if c == "[":
            depth += 1
            continue
        if c == "]":
            depth = max(0, depth - 1)
            continue
        if depth:
            continue
        keep.append(c)
        s_t.append(a)
        e_t.append(b)
    text = "".join(keep)
    words = [(m.group(), float(s_t[m.start()]), float(e_t[m.end() - 1])) for m in re.finditer(r"[A-Za-z']+", text)]
    return re.sub(r"\s+", " ", text).strip(), words


def decode(audio: bytes, sr: int = 48000) -> np.ndarray:
    """Compressed audio from the API as mono float32 at `sr`."""
    with tempfile.TemporaryDirectory() as td:
        src = Path(td) / "a.mp3"
        src.write_bytes(audio)
        pcm = subprocess.run(["ffmpeg", "-loglevel", "error", "-i", str(src), "-f", "s16le", "-ac", "1", "-ar", str(sr), "-"],
                             capture_output=True, check=True).stdout
    return np.frombuffer(pcm, "<i2").astype(np.float32) / 32768


def speak(text: str, voice_id: str, sr: int = 48000, stability: float = 0.5):
    """One line: (mono float32 audio at `sr`, spoken text, word times, billed characters, character times)."""
    cfg = config()
    r = httpx.post(cfg["endpoint"].format(voice_id=voice_id), params={"output_format": "mp3_44100_128"},
                   headers={"xi-api-key": _key(cfg)}, timeout=180,
                   json={"text": text, "model_id": cfg["model"], "voice_settings": {"stability": stability}})
    if r.status_code >= 300:
        raise RuntimeError(f"ElevenLabs HTTP {r.status_code}: {r.text[:300]}")
    d = r.json()
    x = decode(base64.b64decode(d["audio_base64"]), sr)
    al = d.get("alignment") or d.get("normalized_alignment")
    spoken, words = words_from_alignment(al)
    billed = int(r.headers.get("character-cost", len(text)))
    return x, spoken, words, billed, spoken_chars(al)


DIALOGUE_FIELDS = ("inputs", "model_id", "settings")


def dialogue(inputs: list[tuple[str, str]], stability: float = 0.5) -> dict[str, Any]:
    """A stretch of conversation, `inputs` of (text, voice id), voiced as one recording (5:4:21i). Returns the
    response as sent (`audio_base64`, `alignment`, `voice_segments`) with `request_id` and `billed` added, so it
    can be kept as is and split later. Only `DIALOGUE_FIELDS` are sent: Text to Dialogue on `eleven_v3` refuses
    `previous_text`, `next_text`, `previous_request_ids` and `next_request_ids` with a 400 (5:4:21i)."""
    cfg = config()
    body: dict[str, Any] = {"inputs": [{"text": t, "voice_id": v} for t, v in inputs],
                            "model_id": cfg.get("dialogue_model", cfg["model"]), "settings": {"stability": stability}}
    r = httpx.post(cfg["dialogue_endpoint"], params={"output_format": "mp3_44100_128"},
                   headers={"xi-api-key": _key(cfg)}, timeout=300, json=body)
    if r.status_code >= 300:
        raise RuntimeError(f"ElevenLabs dialogue HTTP {r.status_code}: {r.text[:300]}")
    d = r.json()
    d["request_id"] = r.headers.get("request-id")
    d["billed"] = int(r.headers.get("character-cost", sum(len(t) for t, _ in inputs)))
    return d


if __name__ == "__main__":  # list the voices this key can use, for casting a persona's `elevenlabs_voice_id`
    import json

    for v in voices():
        print(json.dumps(v))
