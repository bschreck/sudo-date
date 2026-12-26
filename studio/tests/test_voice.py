"""Pure-Python parts of the dialogue voice tools (Implements 5:4:19c, 5:4:19d)."""

import sys

import numpy as np

from dma_studio.perform import voice as v

SR = 16000


def tone(f0, seconds, sr=SR, amp=0.3):
    t = np.arange(int(seconds * sr)) / sr
    return (amp * (np.sin(2 * np.pi * f0 * t) + 0.5 * np.sin(4 * np.pi * f0 * t))).astype(np.float32)


def test_syllables():
    assert v.syllables("Maybe we should grab the table by the window.") == 12
    assert v.syllables("Those books up there make me feel brave.") == 8


def test_bilabial_letters():
    got = [(w.lower(), l) for _, w, l, _ in v.bilabial_letters("Maybe we should grab the table. Climb, phone, happy")]
    assert got == [("maybe", "m"), ("maybe", "b"), ("grab", "b"), ("table", "b"), ("climb", "m"), ("happy", "p")]


def test_words_match():
    assert v.words_match("Those books up there make me feel brave.", " those books, up there... make me feel brave")
    assert not v.words_match("Make me feel brave.", "make me feel brave brave")


def test_pitch_track_finds_f0():
    f0 = v.pitch_track(tone(220, 0.5), SR)
    voiced = f0[f0 > 0]
    assert len(voiced) > 30
    assert abs(np.median(voiced) - 220) < 3


def test_measure_pitch_range_pauses_and_rate():
    x = np.concatenate([tone(200, 0.6), np.zeros(int(0.3 * SR), np.float32), tone(200 * 2 ** (7 / 12), 0.6)])
    m = v.measure(x, SR, "one two three")
    assert 6 < m["pitch_range_st"] < 8
    assert len(m["pauses"]) == 1 and abs(m["pauses"][0][1] - 0.3) < 0.04
    assert m["clipped"] == 0 and m["clicks"] == 0
    assert abs(m["rate_syl_s"] - 3 / 1.2) < 0.2


def test_finish_levels_trims_and_resamples():
    x = np.concatenate([np.zeros(SR, np.float32), tone(200, 1.0, amp=0.02), np.zeros(SR, np.float32)])
    y = v.finish(x, SR)
    assert abs(len(y) / v.OUT_SR - 1.3) < 0.05
    assert np.abs(y).max() <= 10 ** (v.PEAK_DB / 20) + 1e-3
    rms_db = 20 * np.log10(np.sqrt((y[int(0.2 * v.OUT_SR) : int(1.1 * v.OUT_SR)] ** 2).mean()))
    assert abs(rms_db - v.TARGET_RMS_DB) < 1.5


def test_bilabial_times_finds_the_closure():
    # "ba": voicing with a 60 ms closure where the high band drops out but the low band holds
    rng = np.random.default_rng(0)
    x = tone(150, 0.6) + 0.05 * rng.standard_normal(int(0.6 * SR)).astype(np.float32)
    a, b = int(0.30 * SR), int(0.36 * SR)
    x[a:b] = tone(150, 0.06, amp=0.1)
    got = v.bilabial_times(x, SR, "abba", [("abba", 0.0, 0.6)])
    assert len(got) == 1 and abs(got[0][0] - 0.33) < 0.04


def test_stand_ins_resample_and_refuse(monkeypatch):
    monkeypatch.delitem(sys.modules, "soxr", raising=False)
    monkeypatch.delitem(sys.modules, "soundfile", raising=False)
    v.install_stand_ins()
    import soundfile
    import soxr

    y = soxr.resample(tone(200, 0.5, sr=24000), 24000, 16000, quality="soxr_hq")
    assert len(y) == 8000
    try:
        soundfile.read("x.wav")
    except soundfile.SoundFileRuntimeError:
        pass
    else:
        raise AssertionError("the soundfile stand-in must refuse")
