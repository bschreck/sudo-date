"""Implements 5:4:21c, 5:4:21i, 5:4:21j, 13:9:1d.

Every spoken turn of a date transcript is voiced and given lip-sync curves. The voice is ElevenLabs v3 with the
human's own key, audio tags and all, in the speaker's cast ElevenLabs voice, whose
character timestamps give the word and character times. Runs of lines are voiced together as one dialogue
(5:4:21i), cut at line boundaries to the provider's size and split back into lines with the pauses between them;
a stretch that fails, or `--per-line`, is voiced line by line. A persona with no ElevenLabs voice (or `--voice
chatterbox`) is voiced free by Chatterbox in its cast VCTK voice (5:4:19c), with Whisper's word times, each take
checked to say its line and redone with the next seed (at most three). The word times place the line's M, B and
P (5:4:19d), and Audio2Face-3D v2.3 turns the audio into face curves (5:4:15e), locally and free. Writes
`lines/NN.wav` and `lines/NN.json` (text, seconds, words, characters, bilabials, curves path, the dialogue
stretch and the pause before the line) beside the transcript, and records each paid call in the ledger under
scene `dates`. A voice the human chose (13:9:1d) speaks in place of the slot's cast voice, which takes over if the
provider refuses the chosen one.
"""

from __future__ import annotations

import json
import re
import sys
from pathlib import Path

import numpy as np

from ..recipe import STUDIO_ROOT
from .converse import Persona, display

# tone -> (Chatterbox exaggeration offset, Audio2Face emotion)
TONE = {
    "warm": (0.0, {"joy": 0.3}),
    "playful": (0.15, {"joy": 0.5}),
    "curious": (0.05, {"amazement": 0.2}),
    "amused": (0.15, {"joy": 0.6}),
    "thoughtful": (-0.1, {}),
    "shy": (-0.1, {"joy": 0.2}),
    "excited": (0.2, {"joy": 0.5, "amazement": 0.3}),
    "sincere": (-0.05, {}),
    "wistful": (-0.1, {"sadness": 0.2}),
}

# tone -> the v3 audio tag a line opens with when it opens with no tag of its own (5:4:21i)
TONE_TAG = {"warm": "warmly", "playful": "playfully", "curious": "curiously", "amused": "amused",
            "thoughtful": "thoughtfully", "shy": "shyly", "excited": "excited", "sincere": "sincerely",
            "wistful": "wistfully"}
LINE_PAD = 0.06  # s of a dialogue's silence kept before and after a line's sound
SILENCE_DB = -50.0  # dBFS of 10 ms under which a dialogue is silent
TURN_SEARCH = (-0.3, 1.0)  # s around a segment boundary searched for the pause between turns


def voiced(turn: dict) -> str:
    """The line as sent to ElevenLabs: its own text, opened by its tone's audio tag unless it opens with a tag."""
    say = turn["say"].strip()
    tag = TONE_TAG.get(turn.get("tone", ""))
    return say if not tag or say.startswith("[") else f"[{tag}] {say}"


def _chatterbox(text: str, p: Persona, dx: float, log) -> tuple[np.ndarray, str, list, bool, int]:
    from ..perform import voice

    ref = STUDIO_ROOT / p.voice_ref if p.voice_ref else None
    if ref is not None and not ref.exists():
        log(f"  voice reference {ref} missing; using Chatterbox's built-in voice")
        ref = None
    for seed in range(3):
        y = voice.synthesize(text, ref, exaggeration=min(0.9, max(0.25, p.voice_exaggeration + dx)), seed=seed)
        y48 = voice.finish(y, voice.MODEL_SR)
        heard, words = voice.transcribe(y48, voice.OUT_SR)
        if voice.words_match(text, heard):
            return y48, heard, words, True, seed
        log(f"  seed {seed}: heard {heard!r}")
    return y48, heard, words, False, seed


def _ledger(name: str, chars: int, date_dir: Path) -> None:
    from .. import ledger
    from ..providers import PlannedCall
    from ..providers.elevenlabs import config

    cfg = config()
    ledger.record(PlannedCall("elevenlabs", cfg["model"], f"{date_dir.name}/{name}",
                              round(chars * cfg["usd_per_1k_chars"] / 1000, 4), f"{date_dir.name}:{name}", None), "dates")


def chunks(lines: list[tuple[int, int]], max_chars: int) -> list[list[int]]:
    """Runs of consecutive line numbers of at most `max_chars` characters each (lines given as (index, length));
    a line too long for any stretch stands alone and is voiced by itself (5:4:21i)."""
    out: list[list[int]] = []
    size = 0
    for i, n in lines:
        if out and out[-1][-1] == i - 1 and size + n <= max_chars and n <= max_chars:
            out[-1].append(i)
            size += n
        else:
            out.append([i])
            size = n
    return out


def _eleven(turns: list[dict], personas: dict[str, Persona], date_dir: Path, force: bool, voice_kind: str) -> list[int]:
    """The unprepared lines ElevenLabs voices."""
    return [i for i, turn in enumerate(turns)
            if (force or not (date_dir / "lines" / f"{i:02d}.json").exists())
            and voice_kind != "chatterbox" and personas[turn["speaker"]].elevenlabs_voice]


def groups(turns: list[dict], todo: list[int], per_line: bool) -> list[list[int]]:
    from ..providers.elevenlabs import config

    if per_line:
        return [[i] for i in todo]
    return chunks([(i, len(voiced(turns[i]))) for i in todo], int(config().get("dialogue_max_chars", 1800)))


def plan(date_dir: Path, turns: list[dict], personas: dict[str, Persona], force: bool, voice_kind: str,
         per_line: bool = False) -> list:
    """The paid ElevenLabs calls this run would make: one per stretch of unprepared lines voiced together
    (5:4:21i), or one per line with `per_line`, at the configured estimate."""
    from ..providers import PlannedCall
    from ..providers.elevenlabs import config

    cfg = config()
    out = []
    for g in groups(turns, _eleven(turns, personas, date_dir, force, voice_kind), per_line):
        name = f"line{g[0]:02d}" + (f"-{g[-1]:02d}" if len(g) > 1 else "")
        chars = sum(len(voiced(turns[i])) for i in g)
        out.append(PlannedCall("elevenlabs", cfg["model"], f"{date_dir.name}/{name}",
                               round(chars * cfg["usd_per_1k_chars"] / 1000, 4), f"{date_dir.name}:{g[0]}", None))
    return out


def silences(x: np.ndarray, sr: int, min_s: float = 0.08) -> list[tuple[float, float]]:
    """Runs of at least `min_s` of 10 ms frames under SILENCE_DB, as (start, end) seconds."""
    hop = sr // 100
    n = len(x) // hop
    f = x[:n * hop].astype(np.float64).reshape(n, hop)
    quiet = 20 * np.log10(np.sqrt((f ** 2).mean(1)) + 1e-9) < SILENCE_DB
    out, s = [], None
    for i, q in enumerate(list(quiet) + [False]):
        if q and s is None:
            s = i
        elif not q and s is not None:
            if (i - s) / 100 >= min_s:
                out.append((s / 100, i / 100))
            s = None
    return out


def split_dialogue(d: dict, n: int, sr: int = 48000, x: np.ndarray | None = None) -> list[dict]:
    """A dialogue response (5:4:21i) as its `n` lines. ElevenLabs' voice segments meet end to end, each ending at
    its line's last character time, while the voice runs on about 0.15 s past it and then pauses before the next
    speaker (measured 2026-12-09), so each turn is cut in the silence nearest after its segment boundary: a line
    keeps LINE_PAD of silence either side of its sound, the rest of the pause is the next line's `gap_before`, and
    its words and characters keep the alignment's times (within 0.1 s of Whisper's for most words), measured from
    the cut. Raises ValueError for a response that does not match its lines one to one."""
    import base64

    from ..providers.elevenlabs import decode, spoken_chars, words_from_alignment

    segs = sorted(d.get("voice_segments") or [], key=lambda g: g["dialogue_input_index"])
    if [g["dialogue_input_index"] for g in segs] != list(range(n)):
        raise ValueError(f"{len(segs)} voice segments for {n} lines")
    al = d.get("alignment") or d.get("normalized_alignment")
    if not al:
        raise ValueError("no alignment")
    if x is None:  # `x`: the response's audio already decoded at `sr`
        x = decode(base64.b64decode(d["audio_base64"]), sr)
    total = len(x) / sr
    quiet = silences(x, sr)
    # the turn boundaries: the pause nearest just after each segment boundary, else the boundary itself
    cuts = [(0.0, 0.0)]
    for g in segs[1:]:
        b = float(g["start_time_seconds"])
        near = [q for q in quiet if q[1] > b + TURN_SEARCH[0] and q[0] < b + TURN_SEARCH[1] and q[0] > cuts[-1][1]]
        q = min(near, key=lambda q: abs(q[0] - b - 0.15)) if near else (b, b)
        cuts.append(q)
    cuts.append((total, total))
    st, en = al["character_start_times_seconds"], al["character_end_times_seconds"]
    out, prev = [], None
    for k, g in enumerate(segs):
        lo, hi = g["character_start_index"], g["character_end_index"]
        if hi <= lo or not any(c.isalnum() for c, _, _ in spoken_chars(al, lo, hi)):
            raise ValueError(f"line {k} has no spoken word")
        # the sound of this turn: from the end of the pause before it to the start of the pause after it
        s0 = cuts[k][1] if k else next((q[1] for q in quiet if q[0] <= 0.0), 0.0)
        s1 = cuts[k + 1][0] if k + 1 < n else next((q[0] for q in reversed(quiet) if q[1] >= total - 0.01), total)
        if s1 - s0 < 0.1:
            raise ValueError(f"line {k} sounds for {s1 - s0:.2f} s")
        t0 = max(0.0, s0 - LINE_PAD) if prev is None else max(prev, s0 - LINE_PAD)
        t1 = min(total, s1 + LINE_PAD)
        y = x[int(round(t0 * sr)):int(round(t1 * sr))]
        m = lambda v: round(min(max(float(v), t0), t1) - t0, 4)  # noqa: E731
        sub = {"characters": al["characters"][lo:hi], "character_start_times_seconds": [m(v) for v in st[lo:hi]],
               "character_end_times_seconds": [m(v) for v in en[lo:hi]]}
        spoken, words = words_from_alignment(sub)
        out.append({"x": y, "spoken": spoken, "words": words, "chars": spoken_chars(sub),
                    "gap_before": None if prev is None else round(t0 - prev, 3)})
        prev = t1
    return out


VOICE_ID = re.compile(r"[A-Za-z0-9_]{8,64}")


def speak(say: str, p: Persona, log=print):
    """One line in the persona's ElevenLabs voice (5:4:21c). A chosen voice the provider refuses (13:9:1d) falls
    back to the slot's cast voice for this line and the rest of the date."""
    from ..providers import elevenlabs

    try:
        return elevenlabs.speak(say, p.elevenlabs_voice)
    except RuntimeError as e:
        if not p.fallback_voice or p.fallback_voice == p.elevenlabs_voice:
            raise
        # 13:9:1d: never silent; stderr is an error in Cloud Logging. Once per voice and date: the slot switches.
        msg = (f"VOICE MISSING: chosen voice {p.elevenlabs_voice} for {p.id} refused by ElevenLabs ({str(e)[:200]}); "
               f"using the cast voice {p.fallback_voice} for the rest of this date")
        log(f"  {msg}")
        print(msg, file=sys.stderr, flush=True)
        p.elevenlabs_voice = p.fallback_voice
        return elevenlabs.speak(say, p.elevenlabs_voice)


def voice_lines(date_dir: Path, turns: list[dict], idx: list[int], personas: dict[str, Persona], context: dict,
                log=print) -> dict[int, dict]:
    """A stretch of lines voiced together (5:4:21i), its response kept as `lines/dlg-<hash>.json` so it is paid
    for once; `context` records the stretch's text and request id, though none is sent on (5:4:21i). A single
    line, or a stretch that fails, is voiced line by line."""
    from ..providers import elevenlabs
    from .checkpoint import digest

    inputs = [(voiced(turns[i]), personas[turns[i]["speaker"]].elevenlabs_voice) for i in idx]
    if len(idx) > 1:
        cfg = elevenlabs.config()
        name = f"{idx[0]:02d}-{idx[-1]:02d}"
        # No context is sent (5:4:21i), so a stretch is keyed as a context-free one always was: kept stretches are found.
        cache = date_dir / "lines" / f"dlg-{digest('dialogue', cfg.get('dialogue_model'), inputs, None)}.json"
        try:
            if cache.exists():
                d = json.loads(cache.read_text())
                log(f"  lines {name}: dialogue kept from an earlier try")
            else:
                d = elevenlabs.dialogue(inputs)
                _ledger(f"dialogue{name}", d["billed"], date_dir)
                cache.write_text(json.dumps(d))
            parts = split_dialogue(d, len(idx))
            context["text"] = " ".join(display(t) for t, _ in inputs)
            context["ids"] = [d["request_id"]] if d.get("request_id") else []
            return {i: dict(part, engine="elevenlabs-dialogue", chunk=name) for i, part in zip(idx, parts)}
        except (RuntimeError, ValueError, KeyError, TypeError) as e:
            log(f"  lines {name}: dialogue failed ({str(e)[:160]}); voicing them line by line")
    out = {}
    for i in idx:
        r = speak(voiced(turns[i]), personas[turns[i]["speaker"]], log)
        _ledger(f"line{i:02d}", r[3], date_dir)
        out[i] = {"x": r[0], "spoken": r[1], "words": r[2], "chars": r[4] if len(r) > 4 else [],
                  "gap_before": None, "engine": "elevenlabs", "chunk": None}
    context.pop("ids", None)
    context["text"] = " ".join(display(turns[i]["say"]) for i in idx)
    return out


def load_personas(t: dict) -> dict[str, Persona]:
    """The personas as the conversation used them: its own files when it recorded them, else the built-in ones.
    A voice the human chose (13:9:1d, the transcript's `voices`, one per persona slot) replaces the slot's cast
    ElevenLabs voice, which stays as `fallback_voice`."""
    files = t.get("persona_files") or [str(STUDIO_ROOT / f"dates/personas/{pid}.toml") for pid in t["personas"]]
    ps = {p.id: p for p in (Persona.load(Path(f)) for f in files)}
    for pid, vid in zip(t.get("personas") or [], t.get("voices") or []):
        if pid in ps and isinstance(vid, str) and VOICE_ID.fullmatch(vid):
            ps[pid].fallback_voice = ps[pid].elevenlabs_voice
            ps[pid].elevenlabs_voice = vid
    return ps


def prep(date_dir: Path, personas: dict[str, Persona], log=print, force: bool = False, voice_kind: str = "auto",
         cap_usd: float = 1.0, approve_over_cap: bool = False, per_line: bool = False) -> list[dict]:
    """Voices every line, stretches of them together (5:4:21i) unless `per_line`; stops before the first paid
    call when the run's planned spend passes `cap_usd` (5:4:10a) unless the human approved going over it."""
    from .. import ledger
    from ..perform import speech, voice

    t = json.loads((date_dir / "transcript.json").read_text())
    turns = t["turns"]
    ld = date_dir / "lines"
    ld.mkdir(exist_ok=True)
    for p in list(ld.glob("*")):  # files of an older, longer transcript
        if p.stem.isdigit() and int(p.stem) >= len(turns):
            p.unlink()
    ledger.check_cap(plan(date_dir, turns, personas, force, voice_kind, per_line), cap_usd, approve_over_cap)
    group_of = {i: g for g in groups(turns, _eleven(turns, personas, date_dir, force, voice_kind), per_line) for i in g}
    model = speech.load_model()
    out, ready, context = [], {}, {}
    for i, turn in enumerate(turns):
        meta_p = ld / f"{i:02d}.json"
        if meta_p.exists() and not force:
            out.append(json.loads(meta_p.read_text()))
            continue
        p = personas[turn["speaker"]]
        dx, emo = TONE.get(turn["tone"], (0.0, {}))
        wav = ld / f"{i:02d}.wav"
        text = display(turn["say"])
        chars, gap, chunk = [], None, None
        if i in group_of:
            if i not in ready:
                ready.update(voice_lines(date_dir, turns, group_of[i], personas, context, log))
            r = ready.pop(i)
            y48, words, chars, gap, chunk, engine = r["x"], r["words"], r["chars"], r["gap_before"], r["chunk"], r["engine"]
            ok, seed, heard = True, None, r["spoken"]
            text = r["spoken"]
        else:
            y48, heard, words, ok, seed = _chatterbox(text, p, dx, log)
            engine = "chatterbox"
        voice.write_wav(wav, y48)
        bil = voice.bilabial_times(y48, voice.OUT_SR, text, words) if words else []
        emo = {k: v for k, v in emo.items() if k in getattr(model, "emotions", [])}
        curves = speech.generate(wav, emo, model=model)
        meta = {"i": i, "speaker": turn["speaker"], "text": text, "voiced": turn["say"], "engine": engine,
                "tone": turn["tone"], "action": turn["action"], "seconds": round(len(y48) / voice.OUT_SR, 3),
                "words_ok": ok, "heard": heard, "words": words, "chars": chars, "bilabials": bil,
                "curves": str(curves), "seed": seed, "chunk": chunk, "gap_before": gap}
        meta_p.write_text(json.dumps(meta, indent=1))
        log(f"  line {i:02d} {turn['speaker']}: {meta['seconds']:.1f} s{'' if ok else ' (words differ)'}"
            f"{f' (dialogue {chunk})' if chunk else ''}")
        out.append(meta)
    return out


# Implements 13:4:2a: the free captioned video has no speech synthesis; each line lasts its estimated speaking time.
WORDS_PER_SECOND = 2.6


def caption_seconds(text: str) -> float:
    """Estimated speaking time of a line (5:4:21b), never under 1.4 s so a caption can be read."""
    return round(max(1.4, len(text.split()) / WORDS_PER_SECOND + 0.4), 3)


def prep_captioned(date_dir: Path, log=print) -> list[dict]:
    """Writes `lines/NN.json` for a captioned date: display text, estimated seconds, no audio or face curves."""
    t = json.loads((date_dir / "transcript.json").read_text())
    ld = date_dir / "lines"
    ld.mkdir(exist_ok=True)
    for p in list(ld.glob("*")):
        if p.stem.isdigit():
            p.unlink()
    out = []
    for i, turn in enumerate(t["turns"]):
        text = display(turn["say"])
        meta = {"i": i, "speaker": turn["speaker"], "text": text, "voiced": turn["say"], "engine": "captions",
                "tone": turn.get("tone", "warm"), "action": turn.get("action", "none"),
                "seconds": caption_seconds(text), "words": [], "bilabials": [], "curves": None}
        (ld / f"{i:02d}.json").write_text(json.dumps(meta, indent=1))
        out.append(meta)
    log(f"  {len(out)} captioned lines, {sum(m['seconds'] for m in out):.0f} s")
    return out


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio date prep", description="voice and lip-sync a date (Bible 5:4:21c)")
    ap.add_argument("date_dir", type=Path)
    ap.add_argument("--force", action="store_true")
    ap.add_argument("--voice", choices=["auto", "chatterbox", "captions"], default="auto")
    ap.add_argument("--per-line", action="store_true", help="one ElevenLabs call per line instead of dialogue (5:4:21i)")
    ap.add_argument("--cap", type=float, default=1.0, help="USD this run may plan to spend (5:4:10a)")
    ap.add_argument("--approve-over-cap", action="store_true", help="only after the human approves the overage")
    a = ap.parse_args(argv)
    t = json.loads((a.date_dir / "transcript.json").read_text())
    if a.voice == "captions":
        prep_captioned(a.date_dir)
        return 0
    prep(a.date_dir, load_personas(t), force=a.force, voice_kind=a.voice, cap_usd=a.cap,
         approve_over_cap=a.approve_over_cap, per_line=a.per_line)
    return 0


if __name__ == "__main__":
    sys.exit(main())
