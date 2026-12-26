"""Capture face driver: a video of a person speaking to ARKit face curves with MediaPipe's Face Landmarker.

Implements 5:4:14b (a captured face driver beside the generated one), 5:4:15o (tracking, missing faces,
smoothing, neutral normalisation, head rotation, the `capture` stage), 5:4:15p (the capture-vs-speech
comparison and plot), 5:4:3a (the `capture` stage key).

The output is the same `curves.json` the speech stage writes (5:4:15e: `fps`, `names`, `weights` as one
`{name: weight}` per frame), so any reader of face curves (5:4:17g) takes it unchanged; the head rotation
rides along under its own `head` key, which readers of `names`/`weights` never see. The model file is
data read from `.cache/downloads/face_landmarker/`; nothing here downloads anything.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import shutil
import sys
import time
from dataclasses import asdict, dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

from .. import cache
from ..recipe import STUDIO_ROOT
from .speech import ARKIT_NAMES, arkit_name

FPS = 30
STAGE = "capture"
MODEL_ID = "mediapipe/face_landmarker/float16/1"
MODEL_URL = "https://storage.googleapis.com/mediapipe-models/face_landmarker/face_landmarker/float16/1/face_landmarker.task"
MODEL_PATH = STUDIO_ROOT / ".cache" / "downloads" / "face_landmarker" / "face_landmarker.task"
# MediaPipe's blendshape head gives `_neutral` and 51 of ARKit's 52; these standard controls (5:4:15a) it
# never gives and stay zero in the file (the 16 tongue controls of 5:4:15e are not written at all).
MISSING = ("tongueOut",)
HEAD_NAMES = ("yaw", "pitch", "roll")


@dataclass
class Settings:
    """Everything besides the video's bytes that changes a capture's curves (all part of the stage key)."""

    start: float = 0.0  # s into the video
    end: float | None = None  # s into the video; None = to its end
    neutral: float = 1.0  # s from `start` whose median per control is taken as that control's rest
    min_cutoff: float = 3.0  # one-euro filter: cutoff (Hz) at rest
    beta: float = 0.5  # one-euro filter: how fast the cutoff rises with speed
    d_cutoff: float = 1.0  # one-euro filter: cutoff (Hz) of the speed estimate
    mirror: bool = False  # swap Left and Right (a selfie-mirrored video)
    gains: dict[str, float] = field(default_factory=dict)  # per-control gain after normalisation


# --------------------------------------------------------------------------------------------- pure


def one_euro(t: np.ndarray, x: np.ndarray, min_cutoff: float, beta: float, d_cutoff: float) -> np.ndarray:
    """Casiez et al.'s one-euro filter over samples `x` (N or N x C) at times `t` (s, increasing, any
    spacing): a low-pass whose cutoff rises with the signal's speed, so holds are steady and blinks and
    plosives keep their edges. Each column is filtered on its own."""
    x = np.asarray(x, float)
    flat = x.ndim == 1
    X = x[:, None] if flat else x
    out = np.empty_like(X)
    if len(X) == 0:
        return x.copy()

    def alpha(cut: np.ndarray | float, dt: float) -> np.ndarray | float:
        tau = 1.0 / (2 * math.pi * cut)
        return 1.0 / (1.0 + tau / dt)

    prev = X[0].copy()
    dprev = np.zeros(X.shape[1])
    out[0] = prev
    for i in range(1, len(X)):
        dt = max(float(t[i] - t[i - 1]), 1e-6)
        dx = (X[i] - prev) / dt
        dprev = dprev + alpha(d_cutoff, dt) * (dx - dprev)
        cut = min_cutoff + beta * np.abs(dprev)
        prev = prev + alpha(cut, dt) * (X[i] - prev)
        out[i] = prev
    return out[:, 0] if flat else out


def fill(t_out: np.ndarray, t: np.ndarray, x: np.ndarray) -> np.ndarray:
    """Sample `x` (N x C, NaN rows where no face was found) at `t_out`: linear between the tracked
    frames around a gap, held at the nearest tracked frame before the first and after the last."""
    ok = ~np.isnan(x).any(axis=1)
    if not ok.any():
        raise ValueError("no face found in any frame")
    tv, xv = t[ok], x[ok]
    return np.stack([np.interp(t_out, tv, xv[:, c]) for c in range(x.shape[1])], axis=1)


def missing_frames(t_out: np.ndarray, t: np.ndarray, found: np.ndarray) -> list[int]:
    """Output frames whose nearest source frame had no face."""
    if len(t) == 0:
        return list(range(len(t_out)))
    idx = np.clip(np.searchsorted(t, t_out), 0, len(t) - 1)
    left = np.clip(idx - 1, 0, len(t) - 1)
    near = np.where(np.abs(t[left] - t_out) < np.abs(t[idx] - t_out), left, idx)
    return [int(i) for i in np.nonzero(~found[near])[0]]


def normalise(W: np.ndarray, fps: int, neutral: float, gains: np.ndarray | None = None) -> tuple[np.ndarray, np.ndarray]:
    """Per control: its rest `b` is the median over the first `neutral` seconds, and the weight becomes
    `(w - b) / (1 - b)` clipped to 0..1 (so the rest reads 0 and the control can still reach 1), times its
    gain, clipped to 0..1 again. Returns the weights and the rests."""
    n = max(1, min(len(W), int(round(neutral * fps))))
    b = np.median(W[:n], axis=0)
    b = np.clip(b, 0.0, 0.95)
    out = np.clip((W - b) / (1.0 - b), 0.0, 1.0)
    if gains is not None:
        out = np.clip(out * gains, 0.0, 1.0)
    return out, b


def head_angles(m: np.ndarray) -> tuple[float, float, float]:
    """Yaw, pitch, roll (degrees) of a facial transformation matrix (4x4, MediaPipe's canonical face in
    camera space: x to the image's right, y up, z toward the camera), read as R = Ry(yaw) Rx(pitch) Rz(roll):
    yaw turns about the vertical, pitch nods about x, roll tilts about the line of sight."""
    R = np.asarray(m, float)[:3, :3]
    R = R / np.cbrt(np.linalg.det(R))  # drop the canonical-to-camera scale
    pitch = math.asin(max(-1.0, min(1.0, -R[1, 2])))
    yaw = math.atan2(R[0, 2], R[2, 2])
    roll = math.atan2(R[1, 0], R[1, 1])
    return math.degrees(yaw), math.degrees(pitch), math.degrees(roll)


def swap_sides(name: str) -> str:
    if name.endswith("Left"):
        return name[:-4] + "Right"
    if name.endswith("Right"):
        return name[:-5] + "Left"
    return name


def to_curves(t: np.ndarray, raw: np.ndarray, head: np.ndarray | None, s: Settings) -> dict[str, Any]:
    """From tracked samples to the curves file (5:4:15o). `t` are the source frames' times (s from the
    clip's start), `raw` the 52 ARKit weights per source frame in `ARKIT_NAMES` order (NaN rows where no
    face was found), `head` the yaw, pitch, roll per source frame (or None). Steps: drop the missing
    rows, one-euro smooth the tracked rows at their own times, resample to 30 fps (linear, gaps filled,
    ends held), normalise to the neutral window, apply gains."""
    t = np.asarray(t, float)
    raw = np.asarray(raw, float)
    found = ~np.isnan(raw).any(axis=1)
    if not found.any():
        raise ValueError("no face found in any frame")
    seconds = float(t[-1]) if len(t) else 0.0
    n = int(math.floor(seconds * FPS + 1e-6)) + 1
    t_out = np.arange(n) / FPS
    sm = np.full_like(raw, np.nan)
    sm[found] = np.clip(one_euro(t[found], raw[found], s.min_cutoff, s.beta, s.d_cutoff), 0.0, 1.0)
    W = fill(t_out, t, sm)
    names = list(ARKIT_NAMES)
    gains = np.array([float(s.gains.get(nm, 1.0)) for nm in names])
    W, rest = normalise(W, FPS, s.neutral, gains)
    for nm in MISSING:
        W[:, names.index(nm)] = 0.0
    out: dict[str, Any] = {
        "fps": FPS,
        "names": names,
        "weights": [{nm: round(float(v), 5) for nm, v in zip(names, row)} for row in W],
        "seconds": round(seconds, 4),
        "missing_controls": list(MISSING),
        "missing_frames": missing_frames(t_out, t, found),
        "rest": {nm: round(float(v), 5) for nm, v in zip(names, rest)},
    }
    if head is not None:
        head = np.asarray(head, float)
        hs = np.full_like(head, np.nan)
        hs[found] = one_euro(t[found], head[found], s.min_cutoff, s.beta, s.d_cutoff)
        H = fill(t_out, t, hs)
        k = max(1, min(len(H), int(round(s.neutral * FPS))))
        out["head"] = {
            "names": list(HEAD_NAMES),
            "units": "deg",
            "convention": "R = Ry(yaw) Rx(pitch) Rz(roll) of MediaPipe's facial transformation matrix, camera space "
                          "(x image right, y up, z toward the camera); raw, not relative to `rest`",
            "rest": [round(float(v), 3) for v in np.median(H[:k], axis=0)],
            "frames": [[round(float(v), 3) for v in row] for row in H],
        }
    return out


# --------------------------------------------------------------------------------------------- tracking


def model_hash(path: Path = MODEL_PATH) -> str:
    return hashlib.sha256(Path(path).read_bytes()).hexdigest()


def source_hash() -> str:
    return hashlib.sha256(Path(__file__).read_bytes().replace(b"\r\n", b"\n")).hexdigest()[:16]


def capture_key(video: Path, s: Settings, model_digest: str) -> str:
    """The `capture` stage key (5:4:3a): the video's bytes, the settings, the model file and this source."""
    h = hashlib.sha256()
    with Path(video).open("rb") as fh:
        for chunk in iter(lambda: fh.read(1 << 22), b""):
            h.update(chunk)
    sub = asdict(s)
    sub["gains"] = {k: float(v) for k, v in sorted(s.gains.items())}
    return cache.stage_key(STAGE, {"video": h.hexdigest(), "settings": sub, "fps": FPS},
                           upstream=[model_digest, source_hash()], provider="local", model=MODEL_ID)


def track(video: Path, start: float = 0.0, end: float | None = None, model: Path = MODEL_PATH
          ) -> tuple[np.ndarray, np.ndarray, np.ndarray, dict[str, Any]]:
    """Run the Face Landmarker in VIDEO mode on every frame from `start` to `end` (s). Returns the frames'
    times (s from `start`), the 52 ARKit weights per frame (NaN where no face), yaw/pitch/roll per frame
    (NaN where no face), and facts about the run."""
    import cv2
    import mediapipe as mp
    from mediapipe.tasks.python import BaseOptions
    from mediapipe.tasks.python.vision import FaceLandmarker, FaceLandmarkerOptions, RunningMode

    if not Path(model).exists():
        raise FileNotFoundError(f"Face Landmarker model missing: {model} (fetch {MODEL_URL})")
    cap = cv2.VideoCapture(str(video))
    if not cap.isOpened():
        raise ValueError(f"cannot open video {video}")
    src_fps = cap.get(cv2.CAP_PROP_FPS) or 0.0
    if start > 0:
        cap.set(cv2.CAP_PROP_POS_MSEC, start * 1000.0)
    opts = FaceLandmarkerOptions(base_options=BaseOptions(model_asset_path=str(model)), running_mode=RunningMode.VIDEO,
                                 num_faces=1, output_face_blendshapes=True, output_facial_transformation_matrixes=True)
    ts, rows, heads, given = [], [], [], set()
    last_ms = -1
    t0 = time.perf_counter()
    with FaceLandmarker.create_from_options(opts) as lm:
        while True:
            ok, frame = cap.read()
            if not ok:
                break
            sec = cap.get(cv2.CAP_PROP_POS_MSEC) / 1000.0
            if sec < start - 1e-3:
                continue
            if end is not None and sec > end + 1e-3:
                break
            ms = max(last_ms + 1, int(round(sec * 1000)))
            last_ms = ms
            img = mp.Image(image_format=mp.ImageFormat.SRGB, data=cv2.cvtColor(frame, cv2.COLOR_BGR2RGB))
            r = lm.detect_for_video(img, ms)
            ts.append(sec - start)
            if r.face_blendshapes:
                d = {}
                for c in r.face_blendshapes[0]:
                    if c.category_name == "_neutral":
                        continue
                    d[arkit_name(c.category_name)] = float(c.score)
                given |= set(d)
                rows.append([d.get(n, 0.0) for n in ARKIT_NAMES])
                heads.append(head_angles(np.array(r.facial_transformation_matrixes[0])))
            else:
                rows.append([np.nan] * len(ARKIT_NAMES))
                heads.append((np.nan, np.nan, np.nan))
    cap.release()
    if not ts:
        raise ValueError(f"no frames read from {video} between {start} and {end} s")
    elapsed = time.perf_counter() - t0
    facts = {"source_fps": round(src_fps, 4), "source_frames": len(ts),
             "given_controls": sorted(given), "rtf": round(elapsed / max(ts[-1], 1e-6), 4)}
    t = np.array(ts)
    t -= t[0]
    return t, np.array(rows, float), np.array(heads, float), facts


def generate(video: Path, s: Settings, force: bool = False, model: Path = MODEL_PATH) -> Path:
    """Track (or reuse) one video span's face curves; returns the cached `curves.json` (5:4:15o)."""
    video = Path(video).resolve()
    key = capture_key(video, s, model_hash(model))
    out = cache.stage_dir(STAGE, key) / "curves.json"
    if cache.has(STAGE, key) and not force:
        return out
    t, raw, head, facts = track(video, s.start, s.end, model)
    if s.mirror:
        order = [ARKIT_NAMES.index(swap_sides(n)) for n in ARKIT_NAMES]
        raw = raw[:, order]
        head = head * np.array([-1.0, 1.0, -1.0])
    curves = to_curves(t, raw, head, s)
    lacking = sorted(set(ARKIT_NAMES) - set(facts["given_controls"]))
    curves.update({
        "source": video.name,
        "start": s.start,
        "end": s.end,
        "settings": {k: v for k, v in asdict(s).items() if k not in ("start", "end")},
        "model": MODEL_ID,
        "key": key,
        "source_fps": facts["source_fps"],
        "source_frames": facts["source_frames"],
        "not_given": lacking,
        "rtf": facts["rtf"],
    })
    dst = cache.prepare(STAGE, key)
    (dst / "curves.json").write_text(json.dumps(curves, separators=(",", ":")))
    cache.commit(STAGE, key)
    return out


def curves_path(ref: str) -> Path:
    """`capture:<key or unique prefix>` -> the cached curves file (the counterpart of `speech:<key>`, 5:4:17g)."""
    if not ref.startswith(f"{STAGE}:"):
        raise ValueError(f"not a capture reference: {ref}")
    k = ref.split(":", 1)[1]
    hits = sorted(p for p in (cache.CACHE_DIR / "stages" / STAGE).glob(f"*/{k}*") if (p / ".done").exists())
    if len(hits) != 1:
        raise ValueError(f"face curves {ref}: {len(hits)} cached capture stages match")
    return hits[0] / "curves.json"


def resolve(ref: str | Path) -> Path:
    """A curves reference of either driver (`capture:...`, `speech:...`) or a path."""
    ref = str(ref)
    if ref.startswith(f"{STAGE}:"):
        return curves_path(ref)
    if ref.startswith("speech:"):
        k = ref.split(":", 1)[1]
        hits = sorted(p for p in (cache.CACHE_DIR / "stages" / "speech").glob(f"*/{k}*") if (p / ".done").exists())
        if len(hits) != 1:
            raise ValueError(f"face curves {ref}: {len(hits)} cached speech stages match")
        return hits[0] / "curves.json"
    return Path(ref)


# ------------------------------------------------------------------------------------- compare & plot

# The controls the plot and the comparison look at (5:4:15p), grouped as small multiples.
GROUPS = (
    ("mouth", ("jawOpen", "mouthClose", "mouthPucker", "mouthFunnel")),
    ("smile", ("mouthSmileLeft", "mouthSmileRight")),
    ("brows", ("browInnerUp", "browOuterUpLeft", "browOuterUpRight")),
    ("blink", ("eyeBlinkLeft", "eyeBlinkRight")),
    ("squint", ("eyeSquintLeft", "eyeSquintRight", "cheekSquintLeft", "cheekSquintRight")),
)
UPPER = ("browInnerUp", "browOuterUpLeft", "browOuterUpRight", "browDownLeft", "browDownRight",
         "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft", "eyeWideRight", "cheekSquintLeft", "cheekSquintRight",
         "eyeBlinkLeft", "eyeBlinkRight")


def load(path: Path) -> tuple[dict[str, Any], np.ndarray]:
    c = json.loads(Path(path).read_text())
    return c, np.array([[f[n] for n in ARKIT_NAMES] for f in c["weights"]], float)


def stats(W: np.ndarray, fps: int) -> dict[str, dict[str, float]]:
    """Per control: 95th percentile, standard deviation, and mean absolute speed (units per second)."""
    sp = np.abs(np.diff(W, axis=0)).mean(axis=0) * fps if len(W) > 1 else np.zeros(W.shape[1])
    return {n: {"p95": float(np.percentile(W[:, i], 95)), "std": float(W[:, i].std()), "speed": float(sp[i])}
            for i, n in enumerate(ARKIT_NAMES)}


def compare(a: Path, b: Path) -> dict[str, Any]:
    """Ranges and activity of two curve files, per plotted control and summed over the upper face."""
    ca, Wa = load(a)
    cb, Wb = load(b)
    sa, sb = stats(Wa, ca["fps"]), stats(Wb, cb["fps"])
    names = [n for _, g in GROUPS for n in g]
    rows = {n: {"capture": sa[n], "other": sb[n]} for n in names}
    total = lambda s, k: sum(s[n][k] for n in UPPER)  # noqa: E731
    return {"rows": rows, "upper_std": (total(sa, "std"), total(sb, "std")),
            "upper_p95": (total(sa, "p95"), total(sb, "p95")),
            "upper_speed": (total(sa, "speed"), total(sb, "speed"))}


# Categorical slots 1-4 of the studio's plot palette (dataviz reference palette, light mode).
_SLOTS = ((0x25, 0x7D, 0xE0), (0xF4, 0x72, 0x30), (0x00, 0xB8, 0x94), (0xF2, 0xA6, 0x00))


def plot(path: Path, out: Path, other: Path | None = None) -> Path:
    """Small multiples of the main controls over time (one panel per group, shared 0..1 scale), the head's
    yaw, pitch and roll about its rest below, and, with `other`, a bar panel of each control's 95th
    percentile in this file against the other (Pillow only; 5:4:15p)."""
    from PIL import Image, ImageDraw

    c, W = load(path)
    fps, n = c["fps"], len(W)
    L, R, T, PH, GAP = 70, 220, 40, 110, 26
    head = c.get("head")
    panels = len(GROUPS) + (1 if head else 0)
    bars = other is not None
    Wd = 1500
    Ht = T + panels * (PH + GAP) + (300 if bars else 0) + 20
    img = Image.new("RGB", (Wd, Ht), "white")
    g = ImageDraw.Draw(img)
    ink, grid, muted = (30, 30, 30), (232, 232, 232), (110, 110, 110)
    pw = Wd - L - R
    X = lambda f: L + pw * f / max(1, n - 1)  # noqa: E731
    g.text((L, 10), f"{c.get('source', Path(path).name)} {c.get('start', 0)}-{c.get('end')} s: MediaPipe Face Landmarker -> ARKit, "
                    f"{fps} fps, {n} frames, {len(c.get('missing_frames', []))} without a face (filled)", fill=ink)
    miss = set(c.get("missing_frames", []))
    for k, (title, group) in enumerate(GROUPS):
        top = T + k * (PH + GAP)
        Y = lambda v, top=top: top + PH * (1 - v)  # noqa: E731
        for v in (0.5,):
            g.line([(L, Y(v)), (L + pw, Y(v))], fill=grid)
        for s in range(0, int(n / fps) + 1):
            g.line([(X(s * fps), top), (X(s * fps), top + PH)], fill=grid)
        for f in miss:
            g.line([(X(f), top), (X(f), top + PH)], fill=(250, 225, 225))
        for j, name in enumerate(group):
            v = W[:, ARKIT_NAMES.index(name)]
            g.line([(X(i), Y(float(v[i]))) for i in range(n)], fill=_SLOTS[j], width=2)
            g.rectangle([L + pw + 14, top + 6 + 18 * j, L + pw + 30, top + 14 + 18 * j], fill=_SLOTS[j])
            g.text((L + pw + 36, top + 4 + 18 * j), name, fill=ink)
        g.line([(L, top + PH), (L + pw, top + PH)], fill=muted)
        g.text((8, top + PH / 2 - 6), title, fill=ink)
        for v in (0, 1):
            g.text((L - 18, Y(v) - 6), f"{v}", fill=muted)
    if head:
        top = T + len(GROUPS) * (PH + GAP)
        H = np.array(head["frames"], float) - np.array(head["rest"], float)
        lim = 15.0
        Y = lambda v: top + PH * (0.5 - max(-lim, min(lim, v)) / (2 * lim))  # noqa: E731
        g.line([(L, Y(0)), (L + pw, Y(0))], fill=grid)
        for j, name in enumerate(head["names"]):
            g.line([(X(i), Y(float(H[i, j]))) for i in range(n)], fill=_SLOTS[j], width=2)
            g.rectangle([L + pw + 14, top + 6 + 18 * j, L + pw + 30, top + 14 + 18 * j], fill=_SLOTS[j])
            g.text((L + pw + 36, top + 4 + 18 * j), f"{name} - rest", fill=ink)
        g.line([(L, top + PH), (L + pw, top + PH)], fill=muted)
        g.text((8, top + PH / 2 - 6), "head deg", fill=ink)
        g.text((L - 30, Y(lim) - 6), f"+{lim:.0f}", fill=muted)
        g.text((L - 30, Y(-lim) - 6), f"-{lim:.0f}", fill=muted)
    for s in range(0, int(n / fps) + 1):
        g.text((X(s * fps) - 6, T + panels * (PH + GAP) - GAP + 4), f"{s}s", fill=muted)
    if bars:
        res = compare(path, other)
        names = list(res["rows"])
        top = T + panels * (PH + GAP) + 30
        bh = 220
        g.text((L, top - 22), f"95th percentile per control: capture (slot 1) vs {Path(other).parent.name[:8]} "
                              f"{json.loads(Path(other).read_text()).get('source', '')} (slot 2)", fill=ink)
        slot_w = pw / len(names)
        for i, nm in enumerate(names):
            x0 = L + i * slot_w
            for j, who in enumerate(("capture", "other")):
                v = res["rows"][nm][who]["p95"]
                bx = x0 + 6 + j * (slot_w / 2 - 4)
                g.rectangle([bx, top + bh * (1 - v), bx + slot_w / 2 - 10, top + bh], fill=_SLOTS[j])
            label = nm.replace("Left", "L").replace("Right", "R").replace("mouth", "m.").replace("brow", "b.").replace("eye", "e.").replace("cheek", "c.")
            g.text((x0 + 2, top + bh + 4), label[:12], fill=ink)
        g.line([(L, top + bh), (L + pw, top + bh)], fill=muted)
        g.line([(L, top), (L + pw, top)], fill=grid)
        g.text((L - 18, top - 6), "1", fill=muted)
        g.text((L - 18, top + bh - 6), "0", fill=muted)
    out = Path(out)
    out.parent.mkdir(parents=True, exist_ok=True)
    img.save(out)
    return out


# ------------------------------------------------------------------------------------------------ CLI


def parse_gains(items: list[str] | None) -> dict[str, float]:
    out: dict[str, float] = {}
    for it in items or []:
        name, _, val = it.partition("=")
        out[arkit_name(name)] = float(val)
    return out


def add_arguments(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("video", type=Path)
    ap.add_argument("--start", type=float, default=0.0, help="s into the video where the capture starts")
    ap.add_argument("--end", type=float, help="s into the video where it ends (default: the video's end)")
    ap.add_argument("--neutral", type=float, default=1.0, help="s from --start whose median per control is the rest (reads 0)")
    ap.add_argument("--min-cutoff", type=float, default=3.0, help="one-euro filter cutoff at rest, Hz")
    ap.add_argument("--beta", type=float, default=0.5, help="one-euro filter speed coefficient")
    ap.add_argument("--mirror", action="store_true", help="swap Left and Right controls (a mirrored selfie video)")
    ap.add_argument("--gain", action="append", metavar="NAME=G", help="per-control gain after normalisation (repeatable)")
    ap.add_argument("--force", action="store_true", help="track again even when the curves are cached")
    ap.add_argument("--out", type=Path, help="also copy curves.json here (e.g. a scene's speech/ folder, 5:4:17g)")
    ap.add_argument("--plot", type=Path, help="draw the main controls over time to this PNG (default: plot.png beside the curves)")
    ap.add_argument("--compare", metavar="REF", help="another curves file or speech:<key> to compare ranges against")


def run_cli(a: argparse.Namespace) -> int:
    try:
        s = Settings(start=a.start, end=a.end, neutral=a.neutral, min_cutoff=a.min_cutoff, beta=a.beta,
                     mirror=a.mirror, gains=parse_gains(a.gain))
        out = generate(a.video, s, force=a.force)
        other = resolve(a.compare) if a.compare else None
    except (FileNotFoundError, ValueError, KeyError) as e:
        print(f"studio capture-face: {e}", file=sys.stderr)
        return 2
    c = json.loads(out.read_text())
    print(f"curves: {out} ({len(c['weights'])} frames at {c['fps']} fps from {c['source_frames']} source frames at "
          f"{c['source_fps']} fps; {len(c['missing_frames'])} frames without a face filled; real-time factor {c['rtf']})")
    print(f"reference: capture:{c['key'][:8]}; MediaPipe does not give: {', '.join(c['not_given']) or 'none'}")
    if a.out:
        a.out.parent.mkdir(parents=True, exist_ok=True)
        shutil.copyfile(out, a.out)
        print(f"copied: {a.out}")
    if other is not None:
        res = compare(out, other)
        print(f"{'control':<18}{'capture p95':>12}{'other p95':>11}{'capture std':>13}{'other std':>11}")
        for nm, r in res["rows"].items():
            print(f"{nm:<18}{r['capture']['p95']:>12.3f}{r['other']['p95']:>11.3f}{r['capture']['std']:>13.3f}{r['other']['std']:>11.3f}")
        print(f"upper face (sum over {len(UPPER)} controls): std {res['upper_std'][0]:.3f} vs {res['upper_std'][1]:.3f}, "
              f"p95 {res['upper_p95'][0]:.3f} vs {res['upper_p95'][1]:.3f}")
    print(f"plot: {plot(out, a.plot or out.with_name('plot.png'), other)}")
    return 0


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="studio capture-face", description="video -> ARKit face curves with MediaPipe (Bible 5:4:15o)")
    add_arguments(ap)
    return run_cli(ap.parse_args(argv))


if __name__ == "__main__":
    raise SystemExit(main())
