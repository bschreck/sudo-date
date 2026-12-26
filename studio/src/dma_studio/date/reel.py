"""Implements 13:7:2d: the reel's web-sized files of a rendered date.

`web_files(date_dir)` makes, next to `date.mp4`:
- `web.mp4`: 960x540 H.264 (crf 28, main profile, faststart) with 96 kb/s AAC, a few MB for a 2-minute date;
- `poster.jpg`: one 960x540 frame from early in the first line, under about 100 KB;
- `captions.vtt`: WebVTT cues of who says what, only when the video has no captions burned in (a voiced date,
  13:4:2a), so a muted reel can still be followed.
The worker uploads them with the video (13:4:2b); the sample dates of 13:7:2f are made the same way.
"""

from __future__ import annotations

import json
import re
import subprocess
from pathlib import Path

WEB_W, WEB_H = 960, 540
CRF = 28
HOLD = 0.4  # s a cue stays after its line, as the burned-in captions do (render.CAPTION_HOLD)
WIDTH, MAX_LINES = 58, 2  # a cue is at most two lines of about 58 characters


def spoken(text: str) -> str:
    """The words as heard: audio tags such as `[laughs]` removed (13:7:2b)."""
    return " ".join(re.sub(r"\[[^\]]*\]", " ", text).split())


def vtt_time(s: float) -> str:
    ms = int(round(max(0.0, s) * 1000))
    h, ms = divmod(ms, 3_600_000)
    m, ms = divmod(ms, 60_000)
    sec, ms = divmod(ms, 1000)
    return f"{h:02d}:{m:02d}:{sec:02d}.{ms:03d}"


def pages(text: str) -> list[str]:
    """The line wrapped and split into cues of at most two lines."""
    import textwrap

    lines = textwrap.wrap(text, WIDTH) or [""]
    return [" ".join(lines[i:i + MAX_LINES]) for i in range(0, len(lines), MAX_LINES)]


def _esc(s: str) -> str:
    return s.replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")


def captions_vtt(date_dir: Path) -> str | None:
    """The date's WebVTT captions from `timeline.json` and the prepared lines; None when captions are burned in."""
    from .render import line_metas

    tl = json.loads((date_dir / "timeline.json").read_text())
    metas = {m["i"]: m for m in line_metas(date_dir)}
    if any(m.get("engine") == "captions" for m in metas.values()):
        return None
    tp = date_dir / "transcript.json"
    names = json.loads(tp.read_text()).get("names", {}) if tp.exists() else {}
    cues = []
    for ln in tl["lines"]:
        m = metas.get(ln["i"], {})
        start = float(ln["start"])
        dur = float(ln.get("seconds") or m.get("seconds") or 2.0)
        text = spoken(ln.get("text") or m.get("text") or "")
        if not text:
            continue
        name = names.get(ln["speaker"], ln["speaker"].title())
        ps = pages(text)
        words = [max(1, len(p.split())) for p in ps]
        total, at = sum(words), start
        for k, (p, w) in enumerate(zip(ps, words)):
            end = at + dur * w / total + (HOLD if k == len(ps) - 1 else 0.0)
            cues.append(f"{vtt_time(at)} --> {vtt_time(end)}\n<v {_esc(name)}>{_esc(name)}: {_esc(p)}")
            at += dur * w / total
    return "WEBVTT\n\n" + "\n\n".join(cues) + "\n"


def poster_at(date_dir: Path) -> float:
    """A moment early in the first line, when someone is talking."""
    try:
        tl = json.loads((date_dir / "timeline.json").read_text())
        return float(tl["lines"][0]["start"]) + 1.2 if tl["lines"] else 2.0
    except (OSError, ValueError, KeyError, IndexError):
        return 2.0


def web_files(date_dir: Path, mp4: Path | None = None) -> list[Path]:
    """Makes the reel's files for a rendered date and returns their paths."""
    mp4 = mp4 or date_dir / "date.mp4"
    web, poster = date_dir / "web.mp4", date_dir / "poster.jpg"
    scale = f"scale={WEB_W}:{WEB_H}:flags=lanczos"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(mp4), "-vf", scale, "-c:v", "libx264",
                    "-preset", "medium", "-crf", str(CRF), "-profile:v", "main", "-pix_fmt", "yuv420p",
                    "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart", str(web)], check=True)
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-ss", f"{poster_at(date_dir):.2f}", "-i", str(mp4),
                    "-frames:v", "1", "-vf", scale, "-q:v", "6", str(poster)], check=True)
    out = [web, poster]
    vtt = captions_vtt(date_dir)
    if vtt is not None:
        p = date_dir / "captions.vtt"
        p.write_text(vtt)
        out.append(p)
    return out
