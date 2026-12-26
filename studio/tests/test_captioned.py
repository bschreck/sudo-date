"""Implements 13:4:2a, 13:14:10n: the captioned prep and caption drawing the offline tools keep, without art, keys or audio."""

from __future__ import annotations

import json
import random
import shutil

from PIL import Image

from dma_studio.date import prep as P
from dma_studio.date import render as R


JOB = {"date_id": "d1", "voiced": False, "attempt": 1, "transcript": {
    "date_id": "d1", "personas": ["ada", "bram"], "names": {"ada": "Ada", "bram": "Bram"},
    "turns": [
        {"speaker": "ada", "say": "[warmly] Hi Bram, I love this little library cafe.", "tone": "warm", "action": "sip"},
        {"speaker": "bram", "say": "[chuckles] Me too. The books smell like rain.", "tone": "amused", "action": "gesture"},
        {"speaker": "ada", "say": "Goodbye!", "tone": "warm", "action": "none"},
    ]}}


def write_date(job: dict, root):
    """The job's transcript as a studio date folder (5:4:21b format)."""
    d = root / f"svc_{job['date_id']}"
    if d.exists():
        shutil.rmtree(d)
    d.mkdir(parents=True)
    (d / "transcript.json").write_text(json.dumps(job["transcript"], indent=1, ensure_ascii=False))
    return d


def test_captioned_prep_and_timeline(tmp_path):
    d = write_date(JOB, tmp_path)
    metas = P.prep_captioned(d, log=lambda *_: None)
    assert [m["engine"] for m in metas] == ["captions"] * 3
    assert metas[0]["text"].startswith("Hi Bram") and "[" not in metas[0]["text"]
    assert metas[2]["seconds"] == 1.4  # short lines stay readable
    assert not list((d / "lines").glob("*.wav"))
    tl = R.build(d)
    assert tl.captions and tl.names["bram"] == "Bram"
    starts = [s for s, _ in tl.lines]
    assert starts == sorted(starts) and starts[0] == R.LEAD_IN
    # the speaker talks (open shapes and closures), the listener does not
    s0, m0 = tl.lines[0]
    shapes = {R.speaking(tl.tracks["ada"], s0 + k / R.FPS) for k in range(int(m0["seconds"] * R.FPS))}
    assert {"A"} < shapes and len(shapes) >= 3
    assert R.speaking(tl.tracks["bram"], s0 + 0.5) is None
    assert R.caption_at(s0 + 0.2, tl) == ("Ada", [m0["text"]])
    assert R.caption_at(0.1, tl) is None


def test_caption_is_drawn_and_wrapped(tmp_path):
    d = write_date(JOB, tmp_path)
    P.prep_captioned(d, log=lambda *_: None)
    tl = R.build(d)
    img = Image.new("RGB", (R.W, R.H), (90, 120, 160))
    R.caption(img, tl.lines[0][0] + 0.2, tl)
    assert img.getpixel((R.W // 2, R.H - 40)) != (90, 120, 160)
    assert img.getpixel((R.W // 2, 40)) == (90, 120, 160)
    text = " ".join(f"w{i}" for i in range(90))
    pages = R.caption_pages(text)
    assert len(pages) >= 2 and all(len(p) <= 3 for p in pages)
    assert " ".join(" ".join(p) for p in pages) == text  # nothing is dropped
    assert R.page_at(pages, 0.0) == pages[0] and R.page_at(pages, 0.999) == pages[-1]


def test_talk_cycle_closes_between_words():
    seq = R.talk_cycle("one two three four", 1.0, 2.0, random.Random(1))
    assert len(seq) == 60 and seq[0][0] == 1.0
    assert sum(1 for _, v in seq if v == "A") >= 3


def test_a_refused_chosen_voice_falls_back_to_the_cast_voice(monkeypatch):
    """13:9:1d: if the provider refuses the chosen voice, the line is voiced in the slot's cast voice."""
    from dma_studio.providers import elevenlabs

    calls = []

    def speak(text, voice_id, **_):
        calls.append(voice_id)
        if voice_id == "goneVoice01":
            raise RuntimeError("ElevenLabs HTTP 400: voice_not_found")
        return "audio", text, [], len(text)

    monkeypatch.setattr(elevenlabs, "speak", speak)
    ps = P.load_personas({"personas": ["ada", "bram"], "voices": ["goneVoice01", None]})
    cast_ada = ps["ada"].fallback_voice
    assert P.speak("Hello there", ps["ada"], log=lambda *_: None)[0] == "audio"
    P.speak("Again", ps["ada"], log=lambda *_: None)
    assert calls == ["goneVoice01", cast_ada, cast_ada]
    calls.clear()
    bram = ps["bram"]
    bram.elevenlabs_voice = "goneVoice01"  # no fallback: the error is the provider's
    try:
        P.speak("Hi", bram)
        raise AssertionError("expected the provider error")
    except RuntimeError:
        pass
