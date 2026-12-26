"""Implements 5:4:21d, 5:4:21e, 5:4:21j, 5:4:21k, 5:4:23a, 13:3:3b, 13:4:2c, 13:4:2d, 13:7:2d.

A voiced date (5:4:21c) rendered as one flat 2D shot of any length in its scene (the transcript's `setting`, the
Castle Library Café by default; `scenes.py`), with the style test's take 4 rigs, faces and set (5:4:20). The transcript becomes a timeline: turns follow each other
with short natural gaps; the speaker's mouth follows its own line's audio (5:4:21j) with M, B and P shut,
its brows lift on stressed syllables, its head dips on the stronger ones and it leans in; the listener blinks,
breathes and nods now and then (how the bodies move is `life.py`, 5:4:21k); actions become held-drawing pose changes (a `gesture` raises the speaker's hand while talking,
a `sip` lifts the mug after the line, and a listener may sip during a long line), with gaze down to the mug.
Frames render in parallel worker processes, each encoding its own chunk; the chunks are joined and muxed with
the dialogue.

Run: python -m dma_studio.date.render DATE_DIR --work WORK [--workers N] [--still T] [--seconds S]
"""

from __future__ import annotations

import dataclasses
import json
import math
import multiprocessing as mp
import os
import random
import subprocess
import sys
import time
import wave
from dataclasses import dataclass, field
from pathlib import Path

import cv2
import numpy as np
from PIL import Image

from ..styletest import take2 as T
from ..styletest import take3 as K
from ..styletest.flat2d import blink_amount, track
from . import life as L
from . import scenes as S

W, H, SS, FPS = T.W, T.H, T.SS, T.FPS
SWAP = K.SWAP
LEAD_IN = 1.2  # s before the first line
TAIL = 1.8  # s after the last
GAP = (0.35, 0.7)  # s between turns
SR = 48000

GAZE = {  # pupil offsets (NB px): toward the partner, down to the mug, away in thought
    "ada": {"partner": (6.5, 0.0), "mug": (4.0, 12.0), "away": (-3.0, -7.0)},
    "bram": {"partner": (-6.5, 0.0), "mug": (-5.0, 13.0), "away": (3.0, -7.0)},
}


@dataclass
class Track:
    """Everything one character does over the whole date."""
    speech: list = field(default_factory=list)  # (start, end, [(t, viseme)])
    stress: list = field(default_factory=list)  # stressed syllables: the brows lift on each
    emph: list = field(default_factory=list)  # (t, weight): the stresses that move the head (5:4:21k)
    nods: list = field(default_factory=list)
    blinks: list = field(default_factory=list)
    sched: list = field(default_factory=lambda: [(0.0, "rest")])
    look: list = field(default_factory=list)  # (t, (dx, dy)) keys
    lean: list = field(default_factory=lambda: [(0.0, 0.0)])
    tilt: list = field(default_factory=lambda: [(0.0, 0.0)])
    talk: list = field(default_factory=lambda: [(0.0, 0.0)])  # 1 while speaking, 0 while listening
    shift: list = field(default_factory=lambda: [(0.0, (0.0, 0.0))])  # weight shifts: (torso lean, head tilt)
    life: L.Life = field(default_factory=L.Life)  # its own breathing rhythm and noise
    busy_until: float = 0.0  # end of the last pose event
    last_sip: float = -99.0


@dataclass
class Timeline:
    seconds: float
    lines: list  # (start, meta)
    tracks: dict
    song: str | None = None
    captions: bool = False  # burn in who says what (13:4:2a)
    names: dict = field(default_factory=dict)  # rig -> display name for captions
    cast: dict = field(default_factory=dict)  # slot name -> kit folder drawn in that slot (13:3:1d)
    scene: str | None = None  # the transcript's `setting` (5:4:23a); resolved against WORK when drawn


# Implements 13:4:2a: a captioned line has no audio, so its mouth runs a talking cycle over the line's words and
# its head bobs on word starts.
TALK = ("C", "B", "D", "E", "B", "H", "F", "C")


def talk_cycle(text: str, start: float, dur: float, rng: random.Random) -> list[tuple[float, str]]:
    """One mouth shape per frame: open shapes through each word's slot, closed (A) briefly between words."""
    words = max(1, len(text.split()))
    slot = dur / words
    out = []
    n = max(1, int(round(dur * FPS)))
    for f in range(n):
        u = f / FPS
        k = min(int(u / slot), words - 1)
        within = (u - k * slot) / slot
        if within > 0.82 or within < 0.06:
            out.append((start + u, "A" if within > 0.82 else "B"))
        else:
            out.append((start + u, TALK[(k * 3 + int(within * 3) + rng.randrange(2)) % len(TALK)]))
    return out


def word_stresses(text: str, start: float, dur: float, rng: random.Random) -> list[float]:
    """Stress beats for a captioned line: about every other word start."""
    words = max(1, len(text.split()))
    slot = dur / words
    return [start + k * slot + 0.05 for k in range(words) if k % 2 == 0 and rng.random() < 0.8]


# Ada's sip drawing (5:4:21d): the polygon (rest px) of her lifted hand and mug drawn over her head, like Bram's
# `sip_front`; None until her `ada_sip` art is staged and measured, and while None she cradles her mug instead.
# Measured 2026-12-07 on `ada_sip.png` aligned to `seat_ada.png`: the mug's rim and left side, the handle and the hand.
ADA_SIP_FRONT: list | None = [(908, 942), (960, 915), (1040, 900), (1130, 895), (1165, 900), (1185, 898), (1210, 915),
                              (1260, 955), (1335, 990), (1345, 1160), (940, 1160), (930, 1060)]


def load_cast(date_dir: Path) -> dict:
    """`cast.json`: slot name ("ada" left, "bram" right) -> kit folder drawn there instead of the built-in rig."""
    p = date_dir / "cast.json"
    if not p.exists():
        return {}
    cast = json.loads(p.read_text())
    return {k: str((date_dir / v).resolve() if not Path(v).is_absolute() else v) for k, v in cast.items()
            if k in ("ada", "bram")}


def can_sip(work: Path | None, cast: dict | None = None) -> tuple[str, ...]:
    """Who has a drawn sip: Bram always; Ada once her sip art and its polygon exist; a kit when it has a sip."""
    from ..kit import load as KL

    ok = ADA_SIP_FRONT is not None and work is not None and (Path(work) / "ada_sip.png").exists()
    out = {"bram"} | ({"ada"} if ok else set())
    for slot, d in (cast or {}).items():
        out.discard(slot)
        if KL.can_sip(Path(d)):
            out.add(slot)
    return tuple(sorted(out))


def can_raise(cast: dict | None = None) -> tuple[str, ...]:
    """Who has a drawn raise for gestures: both built-in rigs; a kit only when its raise drawing survived its checks."""
    out = {"ada", "bram"}
    for slot, d in (cast or {}).items():
        if "raise" not in json.loads((Path(d) / "kit.json").read_text())["poses"]:
            out.discard(slot)
    return tuple(sorted(out))


def _sip(tr: Track, who: str, s: float, sippers: tuple[str, ...] = ("bram",)) -> float:
    """Schedule a sip starting at `s`; returns its end. A character with a drawn sip lifts the mug to the lips
    (hold, sip, hold, rest); one without cradles it."""
    if who in sippers:
        steps = [(s + 0.45, "hold"), (s + 0.95, "sip"), (s + 2.55, "hold"), (s + 2.95, "rest")]
    else:
        steps = [(s + 0.45, "hold"), (s + 3.4, "rest")]
    tr.sched += steps
    end = steps[-1][0]
    g = GAZE[who]
    tr.look += [(s + 0.2, g["partner"]), (s + 0.45, g["mug"]), (end - 0.5, g["mug"]), (end - 0.25, g["partner"])]
    tr.busy_until, tr.last_sip = end + 0.1, s
    return end


def line_metas(date_dir: Path) -> list[dict]:
    """The prepared lines of exactly the current transcript's turns, in turn order (stale files of an older,
    longer transcript are ignored)."""
    tp = date_dir / "transcript.json"
    if tp.exists():
        n = len(json.loads(tp.read_text())["turns"])
        idx = range(n)
    else:
        idx = sorted(int(p.stem) for p in (date_dir / "lines").glob("*.json") if p.stem.isdigit())
    return [json.loads((date_dir / "lines" / f"{i:02d}.json").read_text()) for i in idx]


def line_shapes(wav_p: Path, m: dict, start: float) -> list[tuple[float, str]]:
    """The line's mouth shapes from its own audio and character times (5:4:21j)."""
    from ..perform.voice import read_wav
    from .lipsync import chars_from_words, shapes

    x, sr = read_wav(wav_p)
    bil = [b[0] if isinstance(b, (list, tuple)) else b for b in m.get("bilabials") or []]
    chars = m.get("chars") or chars_from_words(m.get("words") or [])
    return shapes(x, sr, chars, bil, start)


def build(date_dir: Path, seed: int = 7, sippers: tuple[str, ...] = ("bram",),
          raisers: tuple[str, ...] = ("ada", "bram")) -> Timeline:
    rng = random.Random(seed)
    metas = line_metas(date_dir)
    whos = sorted({m["speaker"] for m in metas})
    tracks = {w: Track() for w in whos}
    # 5:4:21k: each character's own rhythm comes from its own generator, so the two never share one and the
    # timeline's other choices stay what they were
    lr = {w: random.Random(f"{seed}:{w}:life") for w in whos}
    for w in whos:
        tracks[w].look.append((0.0, GAZE[w]["partner"]))
        tracks[w].life = L.plan(0 if w == "ada" else 1, lr[w])
    lines = []
    t = LEAD_IN
    for k, m in enumerate(metas):
        who = m["speaker"]
        other = next(o for o in whos if o != who)
        tr, lt = tracks[who], tracks[other]
        start = math.ceil(max(t, tr.busy_until + 0.15) * FPS - 1e-6) / FPS  # on a frame, so mouth and audio share a clock (5:4:21j)
        dur = m["seconds"]
        end = start + dur
        lines.append((start, m))
        wav_p = date_dir / "lines" / f"{m['i']:02d}.wav"
        if m.get("curves") or wav_p.exists():
            tr.speech.append((start, end, line_shapes(wav_p, m, start)))  # 5:4:21j: the mouth follows the audio
            st = T.stresses(wav_p, start)
        else:
            tr.speech.append((start, end, talk_cycle(m["text"], start, dur, rng)))
            st = word_stresses(m["text"], start, dur, rng)
        tr.stress += st
        tr.emph += L.emphases(st, lr[who])
        tr.talk += [(start - 0.35, 0.0), (start + 0.25, 1.0), (end, 1.0), (end + 0.8, 0.0)]
        tr.blinks.append(end + 0.15)
        # head and lean: lean in while speaking (more on lean_in), settle after
        lean = 3.0 if m["action"] == "lean_in" else 1.6
        tr.lean += [(start - 0.35, tr.lean[-1][1]), (start + 0.55, lean), (end, lean * 0.8), (end + 1.0, 0.0)]
        tr.tilt += [(start + 0.2, rng.uniform(-2.5, 2.5)), (end, rng.uniform(-2.0, 2.0))]
        # a thinking glance away at the start of some lines
        g = GAZE[who]
        if rng.random() < 0.3 and dur > 2.5:
            tr.look += [(start - 0.05, g["partner"]), (start + 0.15, g["away"]), (start + 0.75, g["away"]), (start + 0.95, g["partner"])]
        # actions
        act = m["action"]
        if act == "gesture" and dur > 1.6 and tr.busy_until < start and who in raisers:
            s = start + 0.25
            e = max(s + 1.4, end - 0.15)
            tr.sched += [(s, "raise"), (e, "rest")]
            tr.busy_until = e + 0.1
        elif act == "sip" and tr.busy_until < end:
            _sip(tr, who, end + 0.15, sippers)
        elif act == "nod":
            tr.nods.append(end + 0.05)
        elif act == "laugh":
            tr.stress += [end + 0.05, end + 0.3, end + 0.55]
            tr.emph += [(end + 0.05, 0.7), (end + 0.3, 0.6), (end + 0.55, 0.5)]
            lt.stress += [end + 0.2]
            lt.emph += [(end + 0.2, 0.6)]
        # the listener: nods on some of the speaker's stresses, may sip during a long line
        for s_ in st[1:]:
            if rng.random() < 0.18:
                lt.nods.append(s_ + 0.1)
        if dur > 5.0 and lt.busy_until < start and start - lt.last_sip > 30 and rng.random() < 0.6:
            s = start + 1.0
            nxt = metas[k + 1] if k + 1 < len(metas) else None
            if s + 3.5 < end or nxt is None or nxt["speaker"] != other:
                _sip(lt, other, s, sippers)
        nxt = metas[k + 1] if k + 1 < len(metas) else None
        gap = nxt.get("gap_before") if nxt and nxt.get("chunk") is not None and nxt.get("chunk") == m.get("chunk") else None
        t = end + (min(max(float(gap), 0.15), 1.2) if gap is not None else rng.uniform(*GAP))  # 5:4:21i: the voices' own pause
    seconds = (lines[-1][0] + metas[-1]["seconds"] if lines else 0) + TAIL
    for w, tr in tracks.items():
        # spontaneous blinks every 2.5 to 5.5 s
        b = rng.uniform(0.5, 2.0)
        while b < seconds:
            tr.blinks.append(b)
            b += rng.uniform(2.5, 5.5)
        tr.blinks.sort()
        tr.stress.sort()
        tr.emph.sort()
        tr.nods = L.thin(tr.nods)
        tr.talk.sort(key=lambda p: p[0])
        tr.shift = L.shifts(seconds, lr[w])
        tr.sched.sort(key=lambda p: p[0])
        tr.sched.append((seconds + 1, tr.sched[-1][1]))
        tr.look.sort(key=lambda p: p[0])
        tr.look.append((seconds + 1, GAZE[w]["partner"]))
        tr.lean.sort(key=lambda p: p[0])
        tr.tilt.sort(key=lambda p: p[0])
    captions = any(m.get("engine") == "captions" for m in metas)
    tp = date_dir / "transcript.json"
    tj = json.loads(tp.read_text()) if tp.exists() else {}
    return Timeline(seconds, lines, tracks, captions=captions, names=tj.get("names", {}), cast=load_cast(date_dir),
                    scene=tj.get("setting"))


# ---------------------------------------------------------------- frames

def pose_at(sched: list, t: float) -> tuple[str, str, float]:
    for (t0, p0), (t1, p1) in zip(sched, sched[1:]):
        if t < t1 - SWAP:
            return p0, p0, 0.0
        if t < t1:
            return p0, p1, (t - (t1 - SWAP)) / SWAP
    return sched[-1][1], sched[-1][1], 0.0


def speaking(tr: Track, t: float):
    for s, e, seq in tr.speech:
        if s <= t <= e:
            i = min(max(int(round((t - s) * FPS)), 0), len(seq) - 1)
            return seq[i][1] if seq else "B"
    return None


PAD = 16  # canvas px around the box a figure's layers can reach


def field_of(A: dict, name: str, rig) -> dict:
    """How far each canvas pixel of a figure's box follows a lean (`g`) and a breath (`b`), in the figure's own
    drawing px, with the unit vectors along and away from its table line (5:4:21k). Made once per character."""
    f = A.setdefault("field", {}).get(name)
    if f is None:
        cfg = rig.cfg
        s = cfg.scale * SS
        m = rig.lines["rest"][0]
        wn = rig.poses["rest"].body.shape[1]
        tx = cfg.x_at[1] * SS - cfg.x_at[0] * s
        x0, x1 = max(0, int(tx) - PAD), min(W * SS, int(tx + wn * s) + PAD)
        r = math.hypot(1.0, m)
        along, away = (1 / r, m / r), (m / r, -1 / r)
        xs = np.arange(x0, x1, dtype=np.float32)[None, :] - cfg.x_at[1] * SS
        ys = np.arange(H * SS, dtype=np.float32)[:, None] - cfg.band_to * SS
        h = np.maximum((away[0] * xs + away[1] * ys) / SS, 0)  # screen px above the table line
        g = h - L.REACH * np.tanh(h / L.REACH)
        b = L.CHEST * np.tanh(g / L.CHEST)
        f = A["field"][name] = {"x": (x0, x1), "g": (g * SS / s).astype(np.float32),
                                "b": (b * SS / s).astype(np.float32), "along": along, "away": away}
    return f


def place(layer: np.ndarray, cfg, m_b: tuple, f: dict, lean: float, lift: float) -> Image.Image:
    """`take2.to_screen` for a figure that bends instead of sliding (5:4:21k): the layer is put on the 2x canvas with
    its band line at `band_to`, and each point above that line is moved along it by tan(`lean` degrees, toward screen
    right) x g and away from it by `lift` x b. One bilinear resampling of the figure's own box, at fractions of a px."""
    s = cfg.scale * SS
    m, b = m_b
    ty = cfg.band_to * SS - (m * cfg.x_at[0] + b) * s
    tx = cfg.x_at[1] * SS - cfg.x_at[0] * s
    x0, x1 = f["x"]
    k = math.tan(math.radians(lean))
    (ax, ay), (nx, ny) = f["along"], f["away"]
    mx = (np.arange(x0, x1, dtype=np.float32)[None, :] - tx) / s - np.float32(k * ax) * f["g"] - np.float32(lift * nx) * f["b"]
    my = (np.arange(H * SS, dtype=np.float32)[:, None] - ty) / s - np.float32(k * ay) * f["g"] - np.float32(lift * ny) * f["b"]
    out = np.zeros((H * SS, W * SS, 4), np.uint8)
    out[:, x0:x1] = cv2.remap(layer, mx.astype(np.float32, copy=False), my.astype(np.float32, copy=False),
                              cv2.INTER_LINEAR, borderMode=cv2.BORDER_CONSTANT, borderValue=(0, 0, 0, 0))
    return Image.fromarray(out, "RGBA")


LAP_SIDE = 3  # screen px of outline on a lap's sides


def tuck_lap(lap: Image.Image) -> Image.Image:
    """The lap (the torso continued below the table top) is kept only where the table covers it: it is cut, column
    by column, at the table's front edge (the lip's bottom), so the table hides the lower body entirely and nothing of
    it shows below the table (13:3:3b). A rounded, outlined bottom under the table read as a sagging body."""
    a = np.asarray(lap).copy()
    h, w = a.shape[:2]
    (cx, cy), (rx, ry), rim = K.TABLE["c"], K.TABLE["r"], K.TABLE["rim"]
    xs = (np.arange(w) + 0.5) / SS
    u = np.clip(np.abs(xs - cx) / rx, 0, 1)
    edge = np.where(np.abs(xs - cx) < rx, cy + rim + ry * np.sqrt(1 - u * u) - 2, 0)  # none beside the table
    yy = np.arange(h)[:, None] / SS
    cols = np.nonzero(a[..., 3].max(0))[0]
    ink = None
    if len(cols):  # the lap's own outline colour, on its outermost column
        on = a[:, cols[0], 3] > 0
        ink = np.median(a[on, cols[0], :3], 0).astype(np.uint8)
    a[..., 3] = np.where(yy < edge[None, :], a[..., 3], 0)
    if ink is not None:
        # where the cut took the lap's own outline off (beside the table's ends), its new sides are outlined again,
        # so no flat patch of body colour shows between the body and the table top (13:3:3b)
        from scipy import ndimage

        on = a[..., 3] > 0
        side = on & ~ndimage.binary_erosion(on, structure=np.ones((1, 2 * LAP_SIDE * SS + 1), bool), border_value=0)
        a[side, :3] = ink
    return Image.fromarray(a, "RGBA")


def match_lap(lap: Image.Image, body: Image.Image) -> Image.Image:
    """Near the table's ends its top edge curves below the body's seam cut, so a strip of lap shows between the two.
    The lap is drawn below the table line and is often lighter, so that strip read as a pale patch of body. Each lap
    column under the body takes the body's own colour from just above its seam, so the body seems to run on behind
    the table, outline included (13:3:3b)."""
    a, b = np.asarray(lap).copy(), np.asarray(body)
    la = a[..., 3]
    cols, rows = np.nonzero(la.any(0))[0], np.nonzero(la.any(1))[0]
    if not len(cols):
        return Image.fromarray(a, "RGBA")
    # 13:4:2c: only the lap's own box can change, so only its columns are read (the same pixels, a fraction of the work)
    x0, x1, y0, y1 = cols[0], cols[-1] + 1, rows[0], rows[-1] + 1
    solid = b[:, x0:x1, 3] == 255
    h = solid.shape[0]
    xs = np.arange(x1 - x0)
    bott = h - 1 - np.argmax(solid[::-1], 0)  # each column's lowest solid body row
    src = np.clip(bott - SS, 0, h - 1)
    ok = solid.any(0) & solid[src, xs]
    box = a[y0:y1, x0:x1]
    below = (np.arange(y0, y1)[:, None] > bott[None, :]) & ok[None, :] & (box[..., 3] > 0)
    box[..., :3] = np.where(below[..., None], b[src, xs + x0, :3][None], box[..., :3])
    return Image.fromarray(a, "RGBA")


def frame(t: float, A: dict, tl: Timeline, rec: dict | None = None) -> Image.Image:
    """The picture at `t`; `rec`, when given, receives the frame's state as the film renderer draws it (13:14:8a)."""
    bg, table, under, candle, rigs, heads = A["bg"], A["table"], A["under"], A["candle"], A["rigs"], A["heads"]
    laps, bodies, fronts, overs = [], [], [], []
    for name, rig in rigs.items():
        cfg, tr = rig.cfg, tl.tracks[name]
        p0, p1, u = pose_at(tr.sched, t)
        vis = speaking(tr, t)
        bob = T.pulse(t, tr.stress)  # the brows only; how the body moves is 5:4:21k
        side = 1 if name == "ada" else -1  # which way the partner sits
        since = min((t - t1 for t1, _ in tr.sched[1:] if t1 - SWAP / 2 <= t), default=9.0)
        mo = L.motion(t, tr.life, track(tr.talk, t), track(tr.lean, t), track(tr.shift, t), track(tr.tilt, t) * 0.6,
                      tr.emph, tr.nods, since)
        fld = field_of(A, name, rig)
        cur = K.shown(rig, p0, p1, u)
        line = rig.lines[cur]
        piv = (cfg.x_at[1], cfg.band_to)
        body = K.smear(rig, "body", p0, p1, u, None)
        # what is at and below the table line never moves: the lap behind the table, the hands and mug on it
        laps.append(tuck_lap(T.to_screen(rig.poses[cur].lap, cfg, line, 0, 0, 0, piv)))
        fronts.append(T.to_screen(K.smear(rig, "front", p0, p1, u, None), cfg, line, 0, 0, 0, piv))
        if rig.poses[cur].over_head is not None:
            overs.append(place(rig.poses[cur].over_head, cfg, line, fld, side * mo.lean, mo.lift))
        head, face = heads[name]
        sipping = cur == "sip"
        bl = blink_amount(t, tr.blinks)
        lid = 0.6 if sipping else (1.0 if bl >= 0.7 else 0.45 if bl > 0.3 else 0.0)
        mouth = "closed" if sipping else K.VISEME[vis] if vis else "smile"
        brow = 9.0 * bob + (3.0 if vis else 0.0)
        hd = K.draw_face(head, face, track(tr.look, t), lid, brow, mouth)
        R = cv2.getRotationMatrix2D(cfg.nb_chin, -side * mo.head_tilt, 1.0)  # toward the partner is face down
        R[1, 2] += mo.head_drop / cfg.scale
        hl = cv2.warpAffine(hd, R, (hd.shape[1], hd.shape[0]), flags=cv2.INTER_LINEAR, borderValue=(0, 0, 0, 0))
        pad = np.zeros((body.shape[0] - hl.shape[0], hl.shape[1], 4), np.uint8)
        bh = Image.fromarray(np.ascontiguousarray(body), "RGBA")
        bh.alpha_composite(Image.fromarray(np.vstack([hl, pad]), "RGBA"))
        bodies.append(place(np.asarray(bh), cfg, line, fld, side * mo.lean, mo.lift))
        laps[-1] = match_lap(laps[-1], bodies[-1])
        if rec is not None:
            look = track(tr.look, t)
            rec.setdefault("chars", {})[name] = {
                "pose": cur, "lean": side * mo.lean, "lift": mo.lift, "rot": -side * mo.head_tilt,
                "drop": mo.head_drop, "look": [float(look[0]), float(look[1])], "lid": lid, "brow": brow,
                "mouth": mouth}
    cv = bg.copy().convert("RGBA")
    for lp in laps:
        cv.alpha_composite(lp)
    c = np.asarray(cv).astype(np.float32)
    c[..., :3] *= A["under_k"] if "under_k" in A else under[..., None] ** UNDER_POW
    cv = Image.fromarray(c.astype(np.uint8), "RGBA")
    tab = table.astype(np.float32)
    shade = np.ones(tab.shape[:2], np.float32)
    ta = tab[..., 3] / 255
    for f in fronts:
        shade *= T.contact_shadow(f, ta)
    tab[..., :3] *= shade[..., None]
    cv.alpha_composite(Image.fromarray(tab.astype(np.uint8), "RGBA"))
    cv.alpha_composite(candle)
    for b, f in zip(bodies, fronts):
        cv.alpha_composite(T.rim(b, solid=f, **A["rim"]))
    for b, f in zip(bodies, fronts):
        cv.alpha_composite(T.rim(f, 0.22, solid=b, **A["rim"]))
    for o in overs:
        cv.alpha_composite(o)
    out = cv.resize((W, H), Image.LANCZOS).convert("RGB")
    if tl.captions:
        caption(out, t, tl)
    if rec is not None:
        cur = caption_at(t, tl) if tl.captions else None
        rec["caption"] = {"name": cur[0], "lines": cur[1]} if cur else None
    return out


def dump_states(date_dir: Path, work: Path, out: Path, frames: tuple[int, int], every: int = 1) -> Path:
    """Implements 13:14:8a: `out` (JSON lines: a header, then each frame's state) and `out.frames/NNNNNN.png`, the
    picture this renderer drew from that state, for `dma-film states` to draw again and `film.parity` to compare."""
    cast = load_cast(date_dir)
    tl = build(date_dir, sippers=can_sip(work, cast), raisers=can_raise(cast))
    tl.scene = S.resolve(tl.scene, work).slug
    A = assets(work, tl.cast, tl.scene)
    pics = out.with_name(out.name + ".frames")
    pics.mkdir(parents=True, exist_ok=True)
    with out.open("w") as f:
        f.write(json.dumps({"scene": tl.scene, "captions": tl.captions, "cast": tl.cast, "seconds": tl.seconds,
                            "names": tl.names}) + "\n")
        for i in range(frames[0], min(frames[1], int(tl.seconds * FPS)), every):
            rec: dict = {"frame": i, "t": i / FPS}
            frame(i / FPS, A, tl, rec).save(pics / f"{i:06d}.png")
            f.write(json.dumps(rec) + "\n")
            f.flush()
    return out


UNDER_POW = np.array([1.0, 1.08, 1.2], np.float32)  # per channel: the shade under the table is cooler
CAPTION_HOLD = 0.4  # s a caption stays after its line


def _font(size: int):
    from PIL import ImageFont

    for path in ("/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf", "/System/Library/Fonts/Supplemental/Arial.ttf",
                 "/Library/Fonts/Arial.ttf"):
        if Path(path).exists():
            return ImageFont.truetype(path, size)
    return ImageFont.load_default(size=size)


def caption_pages(text: str, width: int = 58, max_lines: int = 3) -> list[list[str]]:
    """The line's text wrapped, then split into pages of at most `max_lines` lines (13:4:2a)."""
    import textwrap

    lines = textwrap.wrap(text, width) or [""]
    return [lines[i:i + max_lines] for i in range(0, len(lines), max_lines)]


def page_at(pages: list[list[str]], u: float) -> list[str]:
    """The page showing at fraction `u` of the line, each page held for its share of the words."""
    words = [max(1, sum(len(ln.split()) for ln in pg)) for pg in pages]
    total, acc = sum(words), 0
    for pg, w in zip(pages, words):
        acc += w
        if u * total < acc:
            return pg
    return pages[-1]


def caption_at(t: float, tl: Timeline) -> tuple[str, list[str]] | None:
    """(speaker's display name, caption lines) showing at `t`, if any; long lines page through."""
    for start, m in tl.lines:
        if start <= t <= start + m["seconds"] + CAPTION_HOLD:
            u = min(1.0, max(0.0, (t - start) / max(m["seconds"], 1e-6)))
            return tl.names.get(m["speaker"], m["speaker"].title()), page_at(caption_pages(m["text"]), u)
    return None


def caption(img: Image.Image, t: float, tl: Timeline) -> None:
    """Burns the current line in at the bottom: the speaker's name, then a page of up to three lines (13:4:2a)."""
    from PIL import ImageDraw

    cur = caption_at(t, tl)
    if not cur:
        return
    name, lines = cur
    f_name, f_text = _font(26), _font(30)
    lh = 38
    box_h = 20 + 32 + lh * len(lines) + 14
    x0, x1, y1 = 140, W - 140, H - 28
    y0 = y1 - box_h
    over = Image.new("RGBA", img.size, (0, 0, 0, 0))
    d = ImageDraw.Draw(over)
    d.rounded_rectangle((x0, y0, x1, y1), radius=18, fill=(24, 16, 12, 178))
    d.text((x0 + 26, y0 + 14), name, font=f_name, fill=(255, 214, 150, 255))
    for k, ln in enumerate(lines):
        d.text((x0 + 26, y0 + 14 + 34 + k * lh), ln, font=f_text, fill=(255, 248, 238, 255))
    img.paste(Image.alpha_composite(img.convert("RGBA"), over).convert("RGB"))


def builtin_cfg(work: Path, slot: str) -> T.CharCfg:
    """The built-in rig drawn in `slot` (Ada left, Bram right) with its in-betweens and, for Ada, her sip once its
    art is staged (5:4:21d)."""
    if slot == "ada":
        poses, kw = {**T.ADA.poses, "mid": "ada_mid"}, {}
        if "ada" in can_sip(work):
            poses.update({"sip": "ada_sip", **({"mid_sip": "ada_mid_sip"} if (work / "ada_mid_sip.png").exists() else {})})
            kw["sip_front"] = ADA_SIP_FRONT
        return dataclasses.replace(T.ADA, poses=poses, **kw)
    return dataclasses.replace(T.BRAM, poses={**T.BRAM.poses, "mid": "bram_mid2", "mid_sip": "bram_mid_sip"})


def slot_rig(work: Path, slot: str, cast: dict | None = None) -> tuple:
    """(rig, (head, face)) drawn in `slot`: the kit cast there (13:3:1d), else the built-in rig (also what the film
    atlas baker reads, 13:14:3a)."""
    if cast and slot in cast:
        from ..kit import load as KL

        return KL.rig(Path(cast[slot]), 0 if slot == "ada" else 1, work / ".kit_cache")
    base = T.ADA if slot == "ada" else T.BRAM
    return T.make_rig(work, builtin_cfg(work, slot)), K.build_head(work, base)


def assets(work: Path, cast: dict | None = None, scene: str | None = None) -> dict:
    sc = S.resolve(scene, work)  # 5:4:23a: the date's scene, the café when it cannot be drawn
    bg, _, _ = T.background(work, sc.plate_path(work))
    table, under, candle = K.table_layers(bg, sc.table_rgb, sc.candle, sc.table_material)
    rigs, heads = {}, {}
    for slot in ("ada", "bram"):
        rigs[slot], heads[slot] = slot_rig(work, slot, cast)
    return {"bg": bg, "table": table, "under": under, "candle": candle, "rigs": rigs, "heads": heads,
            "under_k": under[..., None] ** UNDER_POW,  # the shade under the table, raised once, not every frame
            "rim": {"color": sc.rim_rgb, "source": sc.rim_from}, "scene": sc.slug}


# ---------------------------------------------------------------- parallel encode

_A = None
_TL = None
PRESET = "veryfast"  # x264 preset of each chunk (13:4:2c): a fraction of `medium`'s CPU at the same crf


def _init(work: str, tl: Timeline) -> None:
    """A spawned render process loads its own copy of the art (macOS)."""
    global _A, _TL
    cv2.setNumThreads(1)
    _A, _TL = assets(Path(work), tl.cast, tl.scene), tl


def _forked() -> None:
    """A forked render process shares the parent's art, page for page, while it only reads it (Linux, 13:4:2c).
    It must not touch OpenCV's thread settings: resizing a thread pool whose threads stayed behind in the parent
    deadlocks (the parent pins OpenCV to one thread before it draws the art, so there is no pool to inherit)."""


def _chunk(job: tuple[int, int, str]) -> tuple[str, float]:
    a, b, out = job
    t0 = time.monotonic()
    p = subprocess.Popen(["ffmpeg", "-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgb24",
                          "-s", f"{W}x{H}", "-r", str(FPS), "-i", "-", "-c:v", "libx264", "-preset", PRESET,
                          "-threads", "1", "-crf", "20", "-pix_fmt", "yuv420p", out], stdin=subprocess.PIPE)
    for i in range(a, b):
        p.stdin.write(frame(i / FPS, _A, _TL).tobytes())
    p.stdin.close()
    if p.wait():
        raise RuntimeError(f"ffmpeg failed on chunk {a}:{b}")
    return out, time.monotonic() - t0


# 13:4:2c: memory a render needs. The parent holds the art (about 1.9 GB); a forked process shares it and adds its
# frame's canvases and its encoder; a spawned one loads the art again. Files under /tmp live in the cloud
# worker's memory too (the art, music and face weights, about 0.6 GB).
PARENT_GB, FORKED_GB, SPAWNED_GB, FILES_GB = 2.4, 0.8, 2.6, 0.8


def _meminfo() -> dict[str, int]:
    try:
        return {ln.split(":")[0]: int(ln.split()[1]) * 1024 for ln in Path("/proc/meminfo").read_text().splitlines()}
    except (OSError, ValueError, IndexError):
        return {}


def memory_limit_gb() -> float | None:
    """The container's memory limit (cgroup v2 or v1), else the machine's memory (a Cloud Run gen2 worker is a
    small VM of its configured size, with no cgroup limit file), in GB."""
    for f in ("/sys/fs/cgroup/memory.max", "/sys/fs/cgroup/memory/memory.limit_in_bytes"):
        try:
            v = Path(f).read_text().strip()
            if v.isdigit() and int(v) < 1 << 50:
                return int(v) / 1e9
        except OSError:
            pass
    if m := _meminfo().get("MemTotal"):
        return m / 1e9
    try:
        return os.sysconf("SC_PAGE_SIZE") * os.sysconf("SC_PHYS_PAGES") / 1e9
    except (ValueError, OSError):
        return None


def memory_used_gb() -> float | None:
    for f in ("/sys/fs/cgroup/memory.current", "/sys/fs/cgroup/memory/memory.usage_in_bytes"):
        try:
            return int(Path(f).read_text()) / 1e9
        except (OSError, ValueError):
            pass
    m = _meminfo()
    if "MemTotal" in m and "MemAvailable" in m:
        return (m["MemTotal"] - m["MemAvailable"]) / 1e9
    return None


def fit_workers(requested: int, fork: bool, limit_gb: float | None = None, cpus: int | None = None) -> int:
    """As many render processes as asked, no more than the CPUs, and no more than fit in memory (13:4:2c)."""
    n = max(1, min(requested, cpus or os.cpu_count() or 1))
    limit = memory_limit_gb() if limit_gb is None else limit_gb
    if limit:
        room = limit - PARENT_GB - FILES_GB
        n = max(1, min(n, int(room // (FORKED_GB if fork else SPAWNED_GB))))
    return n


def _fmt(s: float) -> str:
    s = int(round(s))
    return f"{s // 60}m{s % 60:02d}s" if s >= 60 else f"{s}s"


def dialogue(date_dir: Path, tl: Timeline, out: Path, music: bool = True) -> Path:
    """Every line at its start, over the date's song (5:4:21h) when the music library exists."""
    from ..perform.voice import read_wav, resample
    from . import music as M

    mix = np.zeros(int((tl.seconds + 0.5) * SR), np.float32)
    spans = []
    for start, m in tl.lines:
        wav_p = date_dir / "lines" / f"{m['i']:02d}.wav"
        if not wav_p.exists():  # a captioned line has no audio (13:4:2a)
            continue
        x, sr = read_wav(wav_p)
        if sr != SR:
            x = resample(x, sr, SR)
        i = int(start * SR)
        if i >= len(mix):
            continue  # a shortened render (--seconds) ends before this line
        k = min(len(x), len(mix) - i)
        mix[i:i + k] += x[:k]
        spans.append((start, start + k / SR))
    song = M.pick(date_dir, S.resolve(tl.scene).music) if music else None
    tl.song = song.name if song else None
    if song:
        mix += M.bed(M.decode(song, SR), len(mix), SR, spans)
    pcm = (np.clip(mix, -1, 1) * 32767).astype("<i2")
    with wave.open(str(out), "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(SR)
        w.writeframes(pcm.tobytes())
    return out


def render_key(tl: Timeline, chunk: int) -> str:
    """What a chunk of frames is drawn from: the timeline, the kits drawn in it and the renderer (13:4:2c)."""
    from .checkpoint import RENDER_VERSION, digest

    kits = {}
    for slot, d in sorted((tl.cast or {}).items()):
        stamp = Path(d).with_suffix(".sha256")
        kits[slot] = stamp.read_text().strip() if stamp.exists() else (Path(d) / "kit.json").read_text()
    body = {k: v for k, v in dataclasses.asdict(tl).items() if k not in ("cast", "song", "lines")}
    # where a line's face curves are kept differs between a fresh try and a restored one; what they say is in
    # the tracks already
    body["lines"] = [(s, {k: v for k, v in m.items() if k != "curves"}) for s, m in tl.lines]
    return digest(RENDER_VERSION, W, H, SS, FPS, chunk, PRESET, body, kits)


def render(date_dir: Path, work: Path, workers: int = 8, seconds: float | None = None, chunk: int = 60,
           music: bool = True, log=print, progress=None, checkpoint=None, stall_seconds: int = 900) -> Path:
    """Renders the date to `date.mp4`. `progress(frames_done, frames_total, seconds_left)` is called when frames
    start and after each chunk (13:4:2d); `checkpoint` keeps each finished chunk and restores those an earlier try
    finished (13:4:2c)."""
    from concurrent.futures import FIRST_COMPLETED, ProcessPoolExecutor, wait
    from concurrent.futures.process import BrokenProcessPool

    global _A, _TL
    t_start = time.monotonic()
    cast = load_cast(date_dir)
    tl = build(date_dir, sippers=can_sip(work, cast), raisers=can_raise(cast))
    tl.scene = S.resolve(tl.scene, work).slug  # resolved once, so every chunk and the song agree (5:4:23a)
    if seconds:
        tl.seconds = min(tl.seconds, seconds)
    n = int(tl.seconds * FPS)
    seg = date_dir / "segments"
    seg.mkdir(exist_ok=True)
    jobs = [(a, min(a + chunk, n), str(seg / f"{a:06d}.mp4")) for a in range(0, n, chunk)]
    key = render_key(tl, chunk)
    done = 0
    todo = []
    for a, b, out in jobs:
        if checkpoint is not None and checkpoint.has_segment(key, a) and checkpoint.restore_segment(key, a, Path(out)):
            done += b - a
        else:
            todo.append((a, b, out))
    fork = sys.platform.startswith("linux") or os.environ.get("DMA_RENDER_FORK") == "1"
    if fork:
        # before any OpenCV call of this process makes a thread pool that the forked processes would inherit
        # without its threads (they hung on 2026-12-09)
        cv2.setNumThreads(1)
    nw = fit_workers(workers, fork)
    lim = memory_limit_gb()
    log(f"  render: {n} frames ({tl.seconds:.0f} s at {FPS} fps, {W}x{H}) in {len(jobs)} chunks, "
        f"{len(jobs) - len(todo)} restored from an earlier try; {nw} {'forked' if fork else 'spawned'} processes"
        + (f", memory limit {lim:.1f} GB" if lim else ""))
    if progress:
        progress(done, n, None)
    if fork and todo:  # the art is drawn once here and shared with every process (13:4:2c)
        t0 = time.monotonic()
        _A, _TL = assets(work, tl.cast, tl.scene), tl
        used = memory_used_gb()
        log(f"  art loaded in {time.monotonic() - t0:.0f} s" + (f", {used:.1f} GB in use" if used else ""))
    t_frames, drawn = time.monotonic(), 0
    while todo:
        ctx = mp.get_context("fork" if fork else "spawn")
        kw = {"initializer": _forked} if fork else {"initializer": _init, "initargs": (str(work), tl)}
        try:
            with ProcessPoolExecutor(nw, mp_context=ctx, **kw) as pool:
                pending = {pool.submit(_chunk, j): j for j in todo}
                while pending:
                    fin, _ = wait(pending, timeout=stall_seconds, return_when=FIRST_COMPLETED)
                    if not fin:
                        # nothing finished for far longer than a chunk takes: the processes are stuck, not slow
                        for p in list(getattr(pool, "_processes", {}).values()):
                            p.kill()
                        pool.shutdown(wait=False, cancel_futures=True)
                        raise RuntimeError(f"no chunk of frames finished in {stall_seconds // 60} minutes; "
                                           f"the render processes were stuck and have been stopped")
                    for f in fin:
                        a, b, out = pending.pop(f)
                        _, took = f.result()
                        todo.remove((a, b, out))
                        if checkpoint is not None:
                            checkpoint.save_segment(key, a, Path(out))
                        done += b - a
                        drawn += b - a
                        el = time.monotonic() - t_frames
                        # the processes finish their first chunks together, so early on the rate of one chunk
                        # times the processes is the better guess
                        rate = max(drawn / el if el > 0 else 0.0, min(nw, len(pending) + 1) * (b - a) / max(took, 1e-3))
                        left = (n - done) / rate if rate else None
                        used = memory_used_gb()
                        log(f"  chunk {len(jobs) - len(todo)}/{len(jobs)}: frames {a}-{b - 1} in {took:.0f} s "
                            f"({took / (b - a):.2f} s a frame in one process); {done}/{n} frames at {rate:.2f} "
                            f"frames/s, {_fmt(time.monotonic() - t_start)} so far"
                            + (f", about {_fmt(left)} left" if left is not None else "")
                            + (f", {used:.1f} GB in use" if used else ""))
                        if progress:
                            progress(done, n, left)
        except BrokenProcessPool:
            # A render process died, as when the kernel's out-of-memory killer took them on 2026-12-09 and
            # Pool.imap waited for their chunks for an hour. The rest is retried with half the processes.
            used = memory_used_gb()
            log(f"  a render process died with {len(todo)} chunks to go"
                + (f" ({used:.1f} of {lim:.1f} GB in use)" if used and lim else ""))
            if nw == 1:
                raise RuntimeError("the render process died (out of memory?)") from None
            nw = max(1, nw // 2)
            log(f"  trying the rest with {nw} processes")
    _A = _TL = None
    lst = seg / "list.txt"
    lst.write_text("".join(f"file '{Path(o).name}'\n" for _, _, o in jobs))
    wav = dialogue(date_dir, tl, date_dir / "dialogue.wav", music)
    mp4 = date_dir / "date.mp4"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-f", "concat", "-safe", "0", "-i", str(lst), "-i", str(wav),
                    "-map", "0:v", "-map", "1:a", "-c:v", "copy", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart",
                    "-shortest", str(mp4)], check=True)
    (date_dir / "timeline.json").write_text(json.dumps(
        {"seconds": tl.seconds, "song": tl.song, "lines": [{"start": round(s, 3), "seconds": round(m["seconds"], 3), "i": m["i"],
                                                            "speaker": m["speaker"], "text": m["text"]}
                                          for s, m in tl.lines],
         "scene": tl.scene, "poses": {w: tr.sched for w, tr in tl.tracks.items()}}, indent=1))
    log(f"  rendered {n} frames in {_fmt(time.monotonic() - t_start)}")
    return mp4


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio date render", description="render a voiced date (Bible 5:4:21d)")
    ap.add_argument("date_dir", type=Path)
    ap.add_argument("--work", type=Path, required=True, help="the style test's art folder (5:4:20)")
    ap.add_argument("--workers", type=int, default=8)
    ap.add_argument("--seconds", type=float, help="render only the first S seconds")
    ap.add_argument("--still", type=float, help="write one frame at T seconds and stop")
    ap.add_argument("--no-music", action="store_true")
    ap.add_argument("--dump-states", type=Path, metavar="FILE", help="write frame states and pictures (13:14:8a)")
    ap.add_argument("--frames", default="0:300", help="with --dump-states: frames a:b[:step]")
    a = ap.parse_args(argv)
    if a.dump_states is not None:
        fr = [int(v) for v in a.frames.split(":")]
        print(dump_states(a.date_dir, a.work, a.dump_states, (fr[0], fr[1]), fr[2] if len(fr) > 2 else 1))
        return 0
    if a.still is not None:
        cast = load_cast(a.date_dir)
        tl = build(a.date_dir, sippers=can_sip(a.work, cast), raisers=can_raise(cast))
        p = a.date_dir / f"still_{a.still:.2f}.png"
        frame(a.still, assets(a.work, tl.cast, tl.scene), tl).save(p)
        print(p)
        return 0
    print(render(a.date_dir, a.work, a.workers, a.seconds, music=not a.no_music))
    return 0


if __name__ == "__main__":
    sys.exit(main())
