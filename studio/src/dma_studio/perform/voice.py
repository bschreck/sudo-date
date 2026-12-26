"""Dialogue voices: text to a character's line with Chatterbox TTS on the CPU or Apple MPS, and the
measurements that pick one take among its variants.

Implements 5:4:19c (Chatterbox, its LGPL-free install, the watermark, the reference voices),
5:4:19d (the variant measurements, the bilabial timing), 5:4:19e (the `studio voice` command).

Chatterbox (Resemble AI, MIT; weights `ResembleAI/chatterbox`, MIT) runs from the files in
`.cache/downloads/chatterbox/`; nothing here downloads anything. librosa, which Chatterbox and its
watermarker import, needs `soxr` and `soundfile` (LGPL-2.1+ libsoxr and libsndfile), which the studio does
not install: before Chatterbox is imported, `install_stand_ins()` puts two small modules in their place, a
polyphase resampler (scipy) for `soxr.resample` and a `soundfile` that refuses to read or write files.
Audio is read and written here with the standard library's `wave` (the reference clips are decoded to wav
beforehand), so neither is ever needed.
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import types
import wave
from fractions import Fraction
from pathlib import Path
from typing import Any

import numpy as np

from ..recipe import STUDIO_ROOT
from .speech import read_wav, resample

MODEL_ID = "ResembleAI/chatterbox"
MODEL_DIR = STUDIO_ROOT / ".cache" / "downloads" / "chatterbox"
MODEL_SR = 24000  # Chatterbox's output rate
OUT_SR = 48000  # the studio's dialogue format: 48 kHz mono 16-bit PCM (5:4:19a)
VARIANT_DIR = STUDIO_ROOT / ".cache" / "voice"
TARGET_RMS_DB = -20.0  # speech-frame loudness every take is levelled to
PEAK_DB = -1.0  # and its peak is held under


# --- the LGPL-free stand-ins (5:4:19c) ---------------------------------------------------------------

def _soxr_resample(x, in_rate, out_rate, quality=None):  # noqa: ARG001 - soxr's signature
    from scipy.signal import resample_poly

    r = Fraction(int(round(out_rate)), int(round(in_rate))).limit_denominator(1000)
    return resample_poly(np.asarray(x, dtype=np.float64), r.numerator, r.denominator).astype(np.asarray(x).dtype)


def install_stand_ins() -> None:
    """Put `soxr` and `soundfile` stand-ins in `sys.modules` unless the real ones are importable."""
    import importlib.machinery
    import importlib.util

    if importlib.util.find_spec("soxr") is None and "soxr" not in sys.modules:
        m = types.ModuleType("soxr")
        m.__doc__ = "dma_studio stand-in for python-soxr (LGPL, not installed): scipy polyphase resampling"
        m.__version__ = "0+dma"
        m.resample = _soxr_resample
        m.__spec__ = importlib.machinery.ModuleSpec("soxr", None)
        sys.modules["soxr"] = m
    if importlib.util.find_spec("soundfile") is None and "soundfile" not in sys.modules:
        m = types.ModuleType("soundfile")
        m.__doc__ = "dma_studio stand-in for python-soundfile (LGPL libsndfile, not installed): no file I/O"

        class SoundFileRuntimeError(RuntimeError):
            pass

        class SoundFile:  # noqa: D401 - only referenced in type hints and isinstance checks
            def __init__(self, *a, **k):
                raise SoundFileRuntimeError("soundfile is not installed in the studio (LGPL); use wave")

        def _refuse(*a, **k):
            raise SoundFileRuntimeError("soundfile is not installed in the studio (LGPL); use wave")

        m.SoundFileRuntimeError = SoundFileRuntimeError
        m.LibsndfileError = SoundFileRuntimeError
        m.SoundFile = SoundFile
        m.read = m.write = m.info = _refuse
        m.__version__ = "0+dma"
        m.__spec__ = importlib.machinery.ModuleSpec("soundfile", None)
        sys.modules["soundfile"] = m


# --- wav I/O ----------------------------------------------------------------------------------------

def write_wav(path: Path, x: np.ndarray, sr: int = OUT_SR) -> Path:
    """Mono 16-bit PCM."""
    path = Path(path)
    path.parent.mkdir(parents=True, exist_ok=True)
    pcm = np.clip(np.round(np.asarray(x, np.float64) * 32767.0), -32768, 32767).astype("<i2")
    with wave.open(str(path), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(sr)
        w.writeframes(pcm.tobytes())
    return path


def finish(x: np.ndarray, sr: int, pad: float = 0.15) -> np.ndarray:
    """A take as the studio stores it: silence trimmed to `pad` s each side, speech frames levelled to
    TARGET_RMS_DB with the peak held under PEAK_DB, at OUT_SR."""
    x = np.asarray(x, np.float64)
    on = _active(x, sr)
    if on.any():
        hop = int(sr * 0.01)
        i0, i1 = np.flatnonzero(on)[[0, -1]]
        a = max(0, i0 * hop - int(pad * sr))
        b = min(len(x), (i1 + 1) * hop + int(pad * sr))
        x = x[a:b]
        on = _active(x, sr)
    hop = int(sr * 0.01)
    frames = _frames(x, hop, hop)
    rms = np.sqrt((frames ** 2).mean(axis=1) + 1e-12)
    speech = rms[on[: len(rms)]] if on.any() else rms
    gain = 10 ** (TARGET_RMS_DB / 20) / np.sqrt((speech ** 2).mean() + 1e-12)
    peak = np.abs(x).max() * gain
    if peak > 10 ** (PEAK_DB / 20):
        gain *= 10 ** (PEAK_DB / 20) / peak
    return resample((x * gain).astype(np.float32), sr, OUT_SR)


# --- measurements (5:4:19d) -------------------------------------------------------------------------

def _frames(x: np.ndarray, size: int, hop: int) -> np.ndarray:
    n = max(0, 1 + (len(x) - size) // hop)
    if n == 0:
        return np.zeros((0, size))
    idx = np.arange(size)[None, :] + hop * np.arange(n)[:, None]
    return np.asarray(x, np.float64)[idx]


def _active(x: np.ndarray, sr: int, floor_db: float = 35.0) -> np.ndarray:
    """10 ms frames whose RMS (30 ms window) is within `floor_db` of the loudest frame's."""
    hop, size = int(sr * 0.01), int(sr * 0.03)
    xp = np.pad(np.asarray(x, np.float64), (size // 2, size // 2))
    f = _frames(xp, size, hop)
    db = 10 * np.log10((f ** 2).mean(axis=1) + 1e-12)
    return db > db.max() - floor_db


def pitch_track(x: np.ndarray, sr: int, fmin: float = 65.0, fmax: float = 500.0,
                hop_s: float = 0.01, threshold: float = 0.15) -> np.ndarray:
    """f0 in Hz every `hop_s` (0 where unvoiced): YIN's cumulative-mean-normalised difference on 40 ms
    frames, the first dip under `threshold` refined by parabolic interpolation, then a 5-frame median."""
    x = np.asarray(x, np.float64)
    hop, size = int(sr * hop_s), int(sr * 0.04)
    tmax = min(int(sr / fmin), size - 1)
    tmin = max(2, int(sr / fmax))
    f = _frames(np.pad(x, (size // 2, size // 2)), size, hop)
    energy = (f ** 2).mean(axis=1)
    loud = 10 * np.log10(energy + 1e-12) > 10 * np.log10(energy.max() + 1e-12) - 30
    f = f - f.mean(axis=1, keepdims=True)
    n = 1 << int(np.ceil(np.log2(2 * size)))
    F = np.fft.rfft(f, n)
    ac = np.fft.irfft(F * np.conj(F), n)[:, : tmax + 2]
    cs = np.concatenate([np.zeros((len(f), 1)), np.cumsum(f ** 2, axis=1)], axis=1)
    taus = np.arange(tmax + 2)
    e0 = cs[:, size - taus.clip(max=size)]  # energy of x[0 : size - tau]
    e1 = cs[:, -1:] - cs[:, taus.clip(max=size)]  # energy of x[tau : size]
    d = e0 + e1 - 2 * ac
    d[:, 0] = 0
    cm = np.cumsum(d[:, 1:], axis=1) / np.arange(1, tmax + 2)
    dn = np.ones_like(d)
    dn[:, 1:] = d[:, 1:] / np.maximum(cm, 1e-12)
    f0 = np.zeros(len(f))
    for i in np.flatnonzero(loud):
        row = dn[i]
        below = np.flatnonzero(row[tmin : tmax + 1] < threshold)
        if not len(below):
            continue
        t = tmin + below[0]
        while t + 1 <= tmax and row[t + 1] < row[t]:
            t += 1
        a, b, c = row[t - 1], row[t], row[t + 1] if t + 1 < len(row) else row[t]
        den = a - 2 * b + c
        tt = t + (0.5 * (a - c) / den if abs(den) > 1e-12 else 0.0)
        f0[i] = sr / tt
    # median over voiced neighbours removes single-frame octave slips
    out = f0.copy()
    for i in np.flatnonzero(f0):
        w = f0[max(0, i - 2) : i + 3]
        out[i] = np.median(w[w > 0])
    return out


def syllables(text: str) -> int:
    """Vowel groups per word, a silent final e after a single vowel dropped (brave, make; not maybe), at
    least one per word (good to about 10 %)."""
    n = 0
    for w in re.findall(r"[a-z']+", text.lower()):
        w = w.replace("'", "")
        groups = re.findall(r"[aeiouy]+", w)
        k = len(groups)
        if w.endswith("e") and not w.endswith(("le", "ee", "ye")) and k > 1 and len(groups[-2]) == 1:
            k -= 1
        n += max(1, k)
    return n


def measure(x: np.ndarray, sr: int, text: str | None = None) -> dict[str, Any]:
    """The numbers a take is picked by: pitch (median Hz, 5th to 95th percentile spread and standard
    deviation in semitones), speaking rate (syllables a second of speech, pauses excluded), the pauses
    (start s, length s, 150 ms or longer of frames 30 dB or more under the loudest, inside the speech
    span, which runs between the first and last frames within 35 dB), loudness dynamics (10th to 90th percentile of
    50 ms speech-frame RMS, dB), and the artefact counters: clipped samples, clicks (a sample step over 8 x
    the local RMS and 0.25 full scale), and the longest inside silence."""
    x = np.asarray(x, np.float64)
    hop = int(sr * 0.01)
    on = _active(x, sr)
    idx = np.flatnonzero(on)
    i0, i1 = (idx[0], idx[-1]) if len(idx) else (0, len(on) - 1)
    loud = _active(x, sr, 30.0)  # a pause is quieter than 30 dB under the peak (breath noise sits above 35)
    pauses = []
    run = None
    for i in range(i0, i1 + 1):
        if not loud[i]:
            run = i if run is None else run
        elif run is not None:
            if (i - run) * 0.01 >= 0.15:
                pauses.append((round(run * 0.01, 2), round((i - run) * 0.01, 2)))
            run = None
    speech_s = (i1 - i0 + 1) * 0.01
    talk_s = speech_s - sum(p[1] for p in pauses)
    f0 = pitch_track(x, sr)
    v = f0[f0 > 0]
    st = 12 * np.log2(v / np.median(v)) if len(v) else np.zeros(1)
    f50 = _frames(x, int(sr * 0.05), int(sr * 0.025))
    db = 10 * np.log10((f50 ** 2).mean(axis=1) + 1e-12)
    sp = db[db > db.max() - 35]
    step = np.abs(np.diff(x))
    loc = np.sqrt(np.convolve(x ** 2, np.ones(hop) / hop, mode="same")[1:] + 1e-12)
    out: dict[str, Any] = {
        "seconds": round(len(x) / sr, 3),
        "speech_s": round(speech_s, 3),
        "lead_s": round(i0 * 0.01, 3),
        "pitch_median_hz": round(float(np.median(v)), 1) if len(v) else 0.0,
        "pitch_range_st": round(float(np.percentile(st, 95) - np.percentile(st, 5)), 2),
        "pitch_sd_st": round(float(st.std()), 2),
        "voiced_frac": round(float(len(v) / max(1, i1 - i0 + 1)), 3),
        "pauses": pauses,
        "longest_pause_s": max((p[1] for p in pauses), default=0.0),
        "loudness_range_db": round(float(np.percentile(sp, 90) - np.percentile(sp, 10)), 2),
        "clipped": int((np.abs(x) >= 0.999).sum()),
        "clicks": int(((step > 8 * loc) & (step > 0.25)).sum()),
    }
    if text:
        out["syllables"] = syllables(text)
        out["rate_syl_s"] = round(out["syllables"] / max(talk_s, 1e-3), 2)
    return out


def band_energy_db(x: np.ndarray, sr: int, lo: float, hi: float, win: float = 0.025,
                   hop: float = 0.005) -> tuple[np.ndarray, np.ndarray]:
    """Frame times (centres, s) and energy (dB) between `lo` and `hi` Hz, 25 ms Hann frames every 5 ms
    (the bilabial evidence of 5:4:19a)."""
    size, h = int(sr * win), int(sr * hop)
    f = _frames(np.pad(np.asarray(x, np.float64), (size // 2, size // 2)), size, h) * np.hanning(size)
    S = np.abs(np.fft.rfft(f, axis=1)) ** 2
    fr = np.fft.rfftfreq(size, 1 / sr)
    band = (fr >= lo) & (fr < hi)
    return np.arange(len(f)) * hop, 10 * np.log10(S[:, band].sum(axis=1) + 1e-12)


BILABIAL = re.compile(r"m+|b+|p+")


def bilabial_letters(text: str) -> list[tuple[int, str, str, float]]:
    """Each M, B or P of `text` in order, as (word index, word, letter, position in the word 0..1),
    skipping silent ones (the b of a final -mb, an m or p before a doubled one)."""
    out = []
    words = re.findall(r"[A-Za-z']+", text)
    for wi, w in enumerate(words):
        lw = w.lower()
        for m in BILABIAL.finditer(lw):
            if m.group() == "b" and m.start() > 0 and lw[m.start() - 1] == "m" and m.end() == len(lw):
                continue
            if m.group().startswith("p") and lw[m.end() : m.end() + 1] == "h":
                continue  # ph is f
            out.append((wi, w, m.group()[0], (m.start() + 0.5) / max(1, len(lw))))
    return out


def bilabial_times(x: np.ndarray, sr: int, text: str, words: list[tuple[str, float, float]],
                   pull: float = 30.0) -> list[tuple[float, str]]:
    """The moment of each M, B and P (s), from word timings (`words` as (word, start, end), e.g. an ASR's
    word timestamps, each span shrunk to its sounding frames) and the audio (25 ms frames every 5 ms): a B or
    an M is where the 1 to 8 kHz energy falls furthest below the 50 to 400 Hz energy (the lips shut while
    the voice, or the nasal murmur, holds), a P where the 1 to 8 kHz energy is lowest (its silent closure),
    each searched over its word widened by 60 ms (split at the midpoint when a word has two; a word-initial
    one within 80 ms of the onset, a word-final one in the last 150 ms), with a pull of `pull` dB per
    word-length toward the letter's proportional place in the word. A word's span ends at its first
    60 ms of silence, so a pause the ASR folds into it is left out."""
    t, hf = band_energy_db(x, sr, 1000, 8000)
    _, lf = band_energy_db(x, sr, 50, 400)
    on = _active(x, sr)
    letters = [b for b in bilabial_letters(text) if b[0] < len(words)]
    spans = {}
    for wi in {b[0] for b in letters}:
        _, s, e = words[wi]
        seg = on[int(s * 100) : int(e * 100) + 1]
        act = np.flatnonzero(seg)
        if len(act):  # an ASR word span can take in the pause after it, and the next word's onset
            a, b = act[0], act[-1] + 1
            quiet = np.convolve(~seg[a:b], np.ones(6, int), mode="valid") == 6  # 60 ms of silence
            if quiet.any():
                b = a + int(np.flatnonzero(quiet)[0])
            s, e = s + a * 0.01, s + b * 0.01
        spans[wi] = (s, e)
    guesses = [spans[wi][0] + pos * (spans[wi][1] - spans[wi][0]) for wi, _, _, pos in letters]
    out = []
    for k, (wi, w, letter, pos) in enumerate(letters):
        s, e = spans[wi]
        guess = guesses[k]
        # two in one word (maybe, bubble) split the word between them at the midpoint of their places
        lo = (guesses[k - 1] + guess) / 2 if k > 0 and letters[k - 1][0] == wi else s - 0.06
        hi = (guess + guesses[k + 1]) / 2 if k + 1 < len(letters) and letters[k + 1][0] == wi else e + 0.06
        if pos < 0.2:  # word-initial: the closure is at the word's onset
            hi = min(hi, s + 0.08)
        elif pos > 0.8:  # word-final
            lo = max(lo, e - 0.15)
        sel = (t >= lo) & (t <= hi)
        if not sel.any():
            out.append((round(guess, 2), f"{letter} {w.lower()}"))
            continue
        ev = hf[sel] if letter == "p" else hf[sel] - lf[sel]
        score = ev + pull * np.abs(t[sel] - guess) / max(e - s, 0.05)
        out.append((round(float(t[sel][np.argmin(score)]), 2), f"{letter} {w.lower()}"))
    return out


ASR_DIR = STUDIO_ROOT / ".cache" / "downloads" / "whisper_small_en"
_ASR = None


def transcribe(x: np.ndarray, sr: int) -> tuple[str, list[tuple[str, float, float]]]:
    """What a take says and when, from Whisper small.en (`openai/whisper-small.en`, Apache 2.0) with word
    timestamps (cross-attention alignment, about 20 to 60 ms): the words check the take says its line and
    nothing else, and time its M, B and P (5:4:19d)."""
    global _ASR
    if _ASR is None:
        if not (ASR_DIR / "model.safetensors").exists():
            raise FileNotFoundError(f"Whisper weights missing in {ASR_DIR} (downloads.toml [whisper_small_en])")
        install_stand_ins()
        from transformers import pipeline

        _ASR = pipeline("automatic-speech-recognition", model=str(ASR_DIR), device="cpu")
    a16 = resample(np.asarray(x, np.float32), sr, 16000)
    r = _ASR({"raw": a16, "sampling_rate": 16000}, return_timestamps="word")
    words = []
    for c in r.get("chunks", []):
        w = re.sub(r"[^A-Za-z']", "", c["text"])
        s, e = c["timestamp"]
        if w:
            words.append((w, float(s), float(e if e is not None else s + 0.3)))
    return r["text"].strip(), words


def words_match(text: str, said: str) -> bool:
    """The take says the line's words, in order, and no others (case and punctuation aside)."""
    norm = lambda s: re.findall(r"[a-z']+", s.lower().replace("’", "'"))  # noqa: E731
    return norm(text) == norm(said)


# --- synthesis (5:4:19c) ----------------------------------------------------------------------------

def device() -> str:
    import torch

    return "mps" if torch.backends.mps.is_available() else "cpu"


_MODEL = None


def load_model(dev: str | None = None):
    """Chatterbox (English) from MODEL_DIR on MPS when there is one, else the CPU."""
    global _MODEL
    if _MODEL is None:
        if not (MODEL_DIR / "t3_cfg.safetensors").exists():
            raise FileNotFoundError(f"Chatterbox weights missing in {MODEL_DIR} (downloads.toml [chatterbox])")
        install_stand_ins()
        from chatterbox.tts import ChatterboxTTS

        _MODEL = ChatterboxTTS.from_local(MODEL_DIR, dev or device())
    return _MODEL


def condition(model, ref: Path | None, exaggeration: float) -> None:
    """Set the voice: the built-in default voice (`conds.pt`) when `ref` is None, else Chatterbox's own
    `prepare_conditionals` steps on a reference wav read with `wave` (the first 10 s for the decoder, the
    first 6 s at 16 kHz for the speech-token prompt and the speaker embedding)."""
    import torch
    from chatterbox.models.s3gen import S3GEN_SR
    from chatterbox.models.s3tokenizer import S3_SR
    from chatterbox.models.t3.modules.cond_enc import T3Cond
    from chatterbox.tts import Conditionals

    if ref is None:
        model.conds = Conditionals.load(MODEL_DIR / "conds.pt", map_location="cpu").to(model.device)
    else:
        x, sr = read_wav(Path(ref))
        ref24 = resample(x, sr, S3GEN_SR).astype(np.float32)
        ref16 = resample(ref24, S3GEN_SR, S3_SR).astype(np.float32)
        gen = model.s3gen.embed_ref(ref24[: model.DEC_COND_LEN], S3GEN_SR, device=model.device)
        plen = model.t3.hp.speech_cond_prompt_len
        toks, _ = model.s3gen.tokenizer.forward([ref16[: model.ENC_COND_LEN]], max_len=plen)
        toks = torch.atleast_2d(toks).to(model.device)
        ve = torch.from_numpy(model.ve.embeds_from_wavs([ref16], sample_rate=S3_SR)).mean(axis=0, keepdim=True)
        t3 = T3Cond(speaker_emb=ve.to(model.device), cond_prompt_speech_tokens=toks,
                    emotion_adv=exaggeration * torch.ones(1, 1, 1)).to(device=model.device)
        model.conds = Conditionals(t3, gen)


def synthesize(text: str, ref: Path | None = None, exaggeration: float = 0.5, cfg_weight: float = 0.5,
               temperature: float = 0.8, seed: int = 0) -> np.ndarray:
    """One take at MODEL_SR, watermarked by Chatterbox's own Perth watermarker (its default)."""
    import torch

    model = load_model()
    condition(model, ref, exaggeration)
    torch.manual_seed(seed)
    np.random.seed(seed)
    wav = model.generate(text, exaggeration=exaggeration, cfg_weight=cfg_weight, temperature=temperature)
    return wav.squeeze(0).cpu().numpy().astype(np.float32)


# --- CLI (5:4:19e) ----------------------------------------------------------------------------------

def add_arguments(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("text", help="the line, or a wav to measure with --measure")
    ap.add_argument("--ref", type=Path, help="reference voice wav (licence-clean, 5:4:19c); default: Chatterbox's built-in voice")
    ap.add_argument("--exaggeration", type=float, default=0.5)
    ap.add_argument("--cfg", type=float, default=0.5, help="classifier-free guidance weight (lower is slower, more deliberate)")
    ap.add_argument("--temperature", type=float, default=0.8)
    ap.add_argument("--seed", type=int, default=0)
    ap.add_argument("--out", type=Path, help="wav to write (48 kHz mono 16-bit); default under .cache/voice/")
    ap.add_argument("--measure", action="store_true", help="only measure the wav given as TEXT (with --line for the rate)")
    ap.add_argument("--line", help="the words of a measured wav (for the speaking rate)")


def run_cli(a: argparse.Namespace) -> int:
    if a.measure:
        x, sr = read_wav(Path(a.text))
        print(json.dumps(measure(x, sr, a.line)))
        return 0
    try:
        y = synthesize(a.text, a.ref, a.exaggeration, a.cfg, a.temperature, a.seed)
    except FileNotFoundError as e:
        print(f"studio voice: {e}", file=sys.stderr)
        return 2
    y48 = finish(y, MODEL_SR)
    slug = re.sub(r"[^a-z0-9]+", "_", a.text.lower())[:24].strip("_")
    voice = a.ref.stem if a.ref else "default"
    out = a.out or VARIANT_DIR / f"{slug}_{voice}_e{a.exaggeration}_c{a.cfg}_t{a.temperature}_s{a.seed}.wav"
    write_wav(out, y48)
    m = measure(y48, OUT_SR, a.text)
    meta = {"text": a.text, "model": MODEL_ID, "ref": str(a.ref) if a.ref else "conds.pt",
            "exaggeration": a.exaggeration, "cfg_weight": a.cfg, "temperature": a.temperature,
            "seed": a.seed, "watermark": "perth implicit (Chatterbox default)", "measure": m}
    Path(out).with_suffix(".json").write_text(json.dumps(meta, indent=1))
    print(f"wav: {out}")
    print(json.dumps(m))
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="studio voice", description="a line of dialogue with Chatterbox TTS (Bible 5:4:19c)")
    add_arguments(ap)
    return run_cli(ap.parse_args(argv))


if __name__ == "__main__":
    raise SystemExit(main())
