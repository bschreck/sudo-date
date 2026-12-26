"""Speech driver: dialogue audio to ARKit face curves with NVIDIA Audio2Face-3D on the CPU, v2.3 Mark (the
regression model, the default) or v3.0 (the diffusion model, identity Mark).

Implements 5:4:15a, 5:4:15c, 5:4:15e (inference, reconstruction, blendshape solve, curve cache),
5:4:15f (speech checks from curves), 5:4:15r (the v3.0 diffusion option), 5:4:3a (the `speech` stage key).

Every step follows NVIDIA's Audio2Face-3D SDK (MIT): the audio window of `executor_regression_core.cpp`
and `audio_accumulator.cpp`, the diffusion windows, GRU state and noise of `executor_diffusion.cpp`,
`executor_diffusion_core.cpp` and `noise.cpp`, the skin and tongue animators of `animator_cuda.cu`, and the
CPU blendshape solver of `blendshape_solver_base.cpp`, `blendshape_solver.cpp` and `bvls.cpp`. The model files are data
(`.npz` read without pickles); nothing here downloads anything.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import sys
import time
import wave
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any

import numpy as np

from .. import cache
from ..recipe import STUDIO_ROOT

FPS = 30
MODEL_ID = "nvidia/Audio2Face-3D-v2.3-Mark"
DEFAULT_DIR = STUDIO_ROOT / ".cache" / "downloads" / "a2f_mark"
MODEL_FILES = (
    "network.onnx",
    "network_info.json",
    "model_config.json",
    "model_data.npz",
    "implicit_emo_db.npz",
    "bs_skin.npz",
    "bs_skin_config.json",
    "bs_tongue.npz",
    "bs_tongue_config.json",
)
# Audio2Face-3D v3.0, the diffusion model (5:4:15e): one network for three identities; the studio runs Mark.
MODEL_ID_V3 = "nvidia/Audio2Face-3D-v3.0"
DEFAULT_DIR_V3 = STUDIO_ROOT / ".cache" / "downloads" / "a2f_v3"
IDENTITY_V3 = "Mark"
MODEL_FILES_V3 = (
    "network.onnx",
    "network_info.json",
    f"model_config_{IDENTITY_V3}.json",
    f"model_data_{IDENTITY_V3}.npz",
    f"bs_skin_{IDENTITY_V3}.npz",
    f"bs_skin_config_{IDENTITY_V3}.json",
    f"bs_tongue_{IDENTITY_V3}.npz",
    f"bs_tongue_config_{IDENTITY_V3}.json",
)

# Apple ARKit's 52 blendshape locations, in ARFaceAnchor's order (5:4:15a).
ARKIT_NAMES = (
    "eyeBlinkLeft", "eyeLookDownLeft", "eyeLookInLeft", "eyeLookOutLeft", "eyeLookUpLeft", "eyeSquintLeft", "eyeWideLeft",
    "eyeBlinkRight", "eyeLookDownRight", "eyeLookInRight", "eyeLookOutRight", "eyeLookUpRight", "eyeSquintRight", "eyeWideRight",
    "jawForward", "jawLeft", "jawRight", "jawOpen",
    "mouthClose", "mouthFunnel", "mouthPucker", "mouthLeft", "mouthRight", "mouthSmileLeft", "mouthSmileRight",
    "mouthFrownLeft", "mouthFrownRight", "mouthDimpleLeft", "mouthDimpleRight", "mouthStretchLeft", "mouthStretchRight",
    "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper", "mouthPressLeft", "mouthPressRight",
    "mouthLowerDownLeft", "mouthLowerDownRight", "mouthUpperUpLeft", "mouthUpperUpRight",
    "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight",
    "cheekPuff", "cheekSquintLeft", "cheekSquintRight", "noseSneerLeft", "noseSneerRight", "tongueOut",
)
_ARKIT_BY_FOLD = {n.lower(): n for n in ARKIT_NAMES}


def arkit_name(name: str) -> str:
    """The exact ARKit camel-case name for any spelling NVIDIA or an exporter uses:
    `EyeBlinkLeft`, `eyeBlinkLeft`, `eye_blink_left`, `JawOpen` ... -> `eyeBlinkLeft`, `jawOpen`.
    An unknown name is an error, never a silent drop (5:4:15e)."""
    key = name.replace("_", "").replace("-", "").replace(" ", "").lower()
    if key not in _ARKIT_BY_FOLD:
        raise KeyError(f"not an ARKit blendshape: {name!r}")
    return _ARKIT_BY_FOLD[key]


def tongue_name(name: str) -> str:
    """NVIDIA's tongue shapes keep their own names in camel case (`TongueTipUp` -> `tongueTipUp`)."""
    if not name.lower().startswith("tongue"):
        raise KeyError(f"not a tongue shape: {name!r}")
    return name[0].lower() + name[1:]


# ---------------------------------------------------------------------------------------------- audio


def read_wav(path: Path) -> tuple[np.ndarray, int]:
    """Mono float32 samples in -1..1 and the sample rate of a PCM wav (8/16/24/32-bit)."""
    with wave.open(str(path), "rb") as w:
        ch, width, sr, n = w.getnchannels(), w.getsampwidth(), w.getframerate(), w.getnframes()
        raw = w.readframes(n)
    if width == 1:
        x = (np.frombuffer(raw, np.uint8).astype(np.float32) - 128.0) / 128.0
    elif width == 2:
        x = np.frombuffer(raw, "<i2").astype(np.float32) / 32768.0
    elif width == 3:
        b = np.frombuffer(raw, np.uint8).reshape(-1, 3).astype(np.int32)
        v = b[:, 0] | (b[:, 1] << 8) | (b[:, 2] << 16)
        x = (np.where(v >= 1 << 23, v - (1 << 24), v)).astype(np.float32) / float(1 << 23)
    elif width == 4:
        x = np.frombuffer(raw, "<i4").astype(np.float32) / float(1 << 31)
    else:
        raise ValueError(f"{path}: unsupported sample width {width}")
    return x.reshape(-1, ch).mean(axis=1).astype(np.float32), sr


def resample(x: np.ndarray, sr_in: int, sr_out: int) -> np.ndarray:
    """Band-limited resampling of a whole clip (FFT, like scipy.signal.resample); identity at equal rates."""
    if sr_in == sr_out:
        return x.astype(np.float32)
    n_out = int(round(len(x) * sr_out / sr_in))
    n_fft = len(x)
    X = np.fft.rfft(x.astype(np.float64))
    keep = min(len(X), n_out // 2 + 1)
    Y = np.zeros(n_out // 2 + 1, np.complex128)
    Y[:keep] = X[:keep]
    if n_out < n_fft and n_out % 2 == 0:
        Y[keep - 1] = Y[keep - 1].real  # the new Nyquist bin is real
    return (np.fft.irfft(Y, n_out) * (n_out / n_fft)).astype(np.float32)


def frame_count(n_samples: int, samplerate: int, fps: int = FPS) -> int:
    """Frames covering the clip: ceil(seconds x fps), as the SDK's low-level sample counts them."""
    return int(np.ceil(n_samples * fps / samplerate - 1e-9))


def windows(audio: np.ndarray, info: dict[str, Any], fps: int = FPS, strength: float = 1.0) -> np.ndarray:
    """The network input for every frame (5:4:15e): frame i reads `buffer_len` samples starting at
    i*samplerate/fps - buffer_ofs, zeros outside the clip, times `input_strength`."""
    ap = info["audio_params"]
    sr, length, ofs = ap["samplerate"], ap["buffer_len"], ap["buffer_ofs"]
    n = frame_count(len(audio), sr, fps)
    padded = np.concatenate([np.zeros(ofs, np.float32), audio.astype(np.float32), np.zeros(length, np.float32)])
    starts = (np.arange(n) * sr) // fps  # integer division, as the SDK's window progress does
    idx = starts[:, None] + np.arange(length)[None, :]
    return (padded[idx] * strength).astype(np.float32)


# --------------------------------------------------------------------------------- blendshape solver


def bvls(A: np.ndarray, b: np.ndarray, lo: np.ndarray, hi: np.ndarray, x0: np.ndarray | None = None) -> np.ndarray:
    """Bounded-variable least squares: argmin ||A x - b||^2 with lo <= x <= hi (an active-set method,
    exact up to round-off, the problem the SDK's `bvls::solveSystem` solves)."""
    H = A.T @ A
    c = A.T @ b
    n = len(c)
    x = np.clip(np.zeros(n) if x0 is None else x0, lo, hi).astype(np.float64)
    # Start with every variable on a bound (nearest bound of the start point), then free them one by one.
    on = np.where(x - lo <= hi - x, -1, 1)  # -1 at lower, +1 at upper, 0 free
    x = np.where(on < 0, lo, hi).astype(np.float64)
    for _ in range(10 * n + 10):
        free = on == 0
        # Solve on the free set with the bound variables fixed.
        while True:
            z = x.copy()
            if free.any():
                F = np.flatnonzero(free)
                rhs = c[F] - H[np.ix_(F, ~free)] @ x[~free]
                z[F] = np.linalg.solve(H[np.ix_(F, F)], rhs)
            viol = free & ((z < lo) | (z > hi))
            if not viol.any():
                x = z
                break
            # Step from x toward z until the first free variable meets its bound; fix it there.
            d = z - x
            with np.errstate(divide="ignore", invalid="ignore"):
                t = np.where(viol & (d < 0), (lo - x) / d, np.where(viol & (d > 0), (hi - x) / d, np.inf))
            j = int(np.argmin(t))
            x = x + max(0.0, float(t[j])) * d
            x[j] = lo[j] if d[j] < 0 else hi[j]
            on[j] = -1 if d[j] < 0 else 1
            free = on == 0
        g = H @ x - c  # gradient of 0.5||Ax-b||^2
        # KKT: at a lower bound the gradient must be >= 0, at an upper bound <= 0.
        kkt = np.where(on < 0, -g, np.where(on > 0, g, 0.0))
        j = int(np.argmax(kkt))
        if kkt[j] <= 1e-10 * max(1.0, float(np.abs(c).max(initial=0.0))):
            return x
        on[j] = 0
    return x


@dataclass
class BlendshapeSolver:
    """The SDK's CPU blendshape solver (5:4:15e) for one shape set: neutral pose, delta poses and config."""

    names: list[str]
    neutral: np.ndarray  # (V*3,) masked
    deltas: np.ndarray  # (V*3, P) masked, all poses
    active: np.ndarray  # (P,) bool
    cancel_pairs: list[tuple[int, int]]  # indices into the active poses
    multipliers: np.ndarray
    offsets: np.ndarray
    scale: float
    temporal: float
    amat: np.ndarray = field(repr=False)
    prev: np.ndarray = field(repr=False)

    @staticmethod
    def _pairs(ids: list[int], active: np.ndarray) -> list[tuple[int, int]]:
        act = [ids[i] for i in range(len(ids)) if active[i]]
        groups: dict[int, list[int]] = {}
        for k, v in enumerate(act):
            groups.setdefault(v, []).append(k)
        return [(g[0], g[1]) for g in groups.values() if len(g) == 2]

    @classmethod
    def build(cls, names: list[str], neutral_full: np.ndarray, deltas_full: np.ndarray, params: dict[str, Any],
              mask: np.ndarray | None = None) -> "BlendshapeSolver":
        """neutral_full (V, 3), deltas_full (P, V, 3); params is a `blendshape_params` table."""
        P = len(names)
        active = np.asarray(params["bsSolveActivePoses"], bool)
        if len(active) != P or not active.any():
            raise ValueError("bsSolveActivePoses does not match the poses")
        rows = np.arange(neutral_full.shape[0]) if mask is None else np.asarray(mask, np.int64)
        neutral = neutral_full[rows].reshape(-1).astype(np.float64)
        deltas = deltas_full[:, rows].reshape(P, -1).T.astype(np.float64)
        D = deltas[:, active]
        na = int(active.sum())
        sym = cls._pairs(list(params["bsSolveSymmetryPoses"]), active)
        S = np.zeros((len(sym), na))
        for r, (i, j) in enumerate(sym):
            S[r, i], S[r, j] = 1.0, -1.0
        diag = float(np.linalg.norm(neutral_full.max(axis=0) - neutral_full.min(axis=0)))
        scale = (diag / float(params.get("templateBBSize", 54.7))) ** 2
        L1, L2 = float(params["strengthL1regularization"]), float(params["strengthL2regularization"])
        T, Sy = float(params["strengthTemporalSmoothing"]), float(params["strengthSymmetry"])
        amat = (D.T @ D + L1 * L1 * 0.25 * scale * np.ones((na, na)) + L2 * 10.0 * scale * np.eye(na)
                + T * 100.0 * scale * np.eye(na) + Sy * 10.0 * scale * S.T @ S)
        return cls(names=list(names), neutral=neutral, deltas=D, active=active,
                   cancel_pairs=cls._pairs(list(params["bsSolveCancelPoses"]), active),
                   multipliers=np.asarray(params["bsWeightMultipliers"], np.float64),
                   offsets=np.asarray(params["bsWeightOffsets"], np.float64),
                   scale=scale, temporal=T, amat=amat, prev=np.zeros(na))

    def reset(self) -> None:
        self.prev = np.zeros(int(self.active.sum()))

    def solve(self, pose: np.ndarray) -> np.ndarray:
        """Weights (all P poses) for one frame's masked pose (V*3,); carries the temporal term to the next frame."""
        b = self.deltas.T @ (pose.astype(np.float64) - self.neutral) + self.temporal * self.scale * self.prev
        na = len(b)
        lo, hi = np.zeros(na), np.ones(na)
        # amat is the regularised normal matrix and bvls() minimises |amat x - b|^2, so the
        # system is squared once more. That is deliberate parity, not a slip: the SDK does the same.
        # audio2face-3d-sdk blendshape_solver_base.cpp:647 builds data.AMat = ATA + regs;
        # blendshape_solver.cpp:232 calls bvls::solveSystem(x, AMat, b = ATb + T*scale*prev, l, u);
        # bvls.cpp:102 costAndGradient takes r = A_mat * x - B_mat; blendshape_solver.cpp:234-238
        # re-solves with the cancel pairs capped at 1e-10, as below. Changing it would move every curve off the SDK's.
        x = bvls(self.amat, b, lo, hi)
        if self.cancel_pairs:
            for i, j in self.cancel_pairs:
                hi[j if x[i] >= x[j] else i] = 1e-10
            x = bvls(self.amat, b, lo, hi)
        self.prev = x
        out = np.zeros(len(self.names))
        out[self.active] = x
        return out * self.multipliers + self.offsets


# ---------------------------------------------------------------------------------------------- model


def _npz(path: Path) -> dict[str, np.ndarray]:
    with np.load(path, allow_pickle=False) as z:
        return {k: z[k] for k in z.files}


def _names(arr: np.ndarray) -> list[str]:
    return [n.decode() if isinstance(n, bytes) else str(n) for n in arr.tolist()]


@dataclass(frozen=True)
class ModelSpec:
    """One speech model option (5:4:15e): its Hugging Face id, folder setting, default folder and files."""

    id: str
    dir_key: str  # the `providers.toml` `[speech]` key naming its folder
    default_dir: Path
    files: tuple[str, ...]
    diffusion: bool = False


MODELS = {
    "v2.3": ModelSpec(MODEL_ID, "dir", DEFAULT_DIR, MODEL_FILES),
    "v3.0": ModelSpec(MODEL_ID_V3, "dir_v3", DEFAULT_DIR_V3, MODEL_FILES_V3, diffusion=True),
}
DEFAULT_MODEL = "v2.3"


def _speech_config() -> dict[str, Any]:
    try:
        from ..providers import config

        return config().get("speech", {})
    except Exception:  # a missing or partial providers.toml still finds the default folders
        return {}


def model_version(version: str | None = None) -> str:
    """The model option: the one asked for (`v2.3`, `2.3`, `v3`, `v3.0` ...), else `providers.toml`
    `[speech] default`, else v2.3 (5:4:15c)."""
    v = str(version or _speech_config().get("default") or DEFAULT_MODEL).lower().removeprefix("v")
    v = {"3": "3.0", "2": "2.3"}.get(v, v)
    if f"v{v}" not in MODELS:
        raise ValueError(f"unknown speech model {version!r}; one of {', '.join(MODELS)}")
    return f"v{v}"


def model_dir(version: str = DEFAULT_MODEL) -> Path:
    """A model's folder, from `providers.toml` `[speech]` (5:4:15c), else its default download folder."""
    spec = MODELS[model_version(version)]
    d = _speech_config().get(spec.dir_key)
    return (STUDIO_ROOT / d) if d else spec.default_dir


def model_available(d: Path | None = None, version: str = DEFAULT_MODEL) -> bool:
    d = d or model_dir(version)
    return all((d / f).exists() for f in MODELS[model_version(version)].files)


def model_hash(d: Path | None = None, version: str = DEFAULT_MODEL) -> str:
    """SHA-256 over the bytes of every model file used (names and content, never paths or mtimes)."""
    d = d or model_dir(version)
    h = hashlib.sha256()
    for f in MODELS[model_version(version)].files:
        h.update(f.encode() + b"\0")
        with (d / f).open("rb") as fh:
            for chunk in iter(lambda: fh.read(1 << 22), b""):
                h.update(chunk)
    return h.hexdigest()


def source_hash() -> str:
    return hashlib.sha256(Path(__file__).read_bytes().replace(b"\r\n", b"\n")).hexdigest()[:16]


class _MarkFace:
    """What both Audio2Face-3D models share once their network has spoken (5:4:15e): the skin and tongue
    animators, the ARKit and tongue blendshape solves on Mark's face, the emotion names, and the lip gap of
    5:4:15f. The ONNX session is opened on first use, so measuring lips never loads the network."""

    version = DEFAULT_MODEL
    model_id = MODEL_ID

    def _open(self, d: Path, threads: int) -> None:
        if not model_available(d, self.version):
            missing = [f for f in MODELS[self.version].files if not (d / f).exists()]
            raise FileNotFoundError(f"Audio2Face-3D model files missing in {d}: {', '.join(missing)}")
        self.dir, self.threads, self._session = d, threads, None

    @property
    def session(self):
        if self._session is None:
            import onnxruntime as ort

            so = ort.SessionOptions()
            if self.threads:
                so.intra_op_num_threads = self.threads
            self._session = ort.InferenceSession(str(self.dir / "network.onnx"), so, providers=["CPUExecutionProvider"])
        return self._session

    def _setup_face(self, neutral_skin: np.ndarray, lip_open: np.ndarray, eye_close: np.ndarray,
                    neutral_tongue: np.ndarray, skin_bs: dict, tongue_bs: dict, skin_par: dict, tongue_par: dict) -> None:
        # Skin: only the solver's frontal-mask vertices are rebuilt (every animator step is per vertex,
        # except the face mask's height range, which is taken over the whole neutral).
        self.mask = skin_bs["frontalMask"].astype(np.int64)
        y = neutral_skin[:, 1]
        ynorm = (y - y.min()) / (y.max() - y.min())
        lower = 1.0 / (1.0 + np.exp(-(self.cfg["face_mask_level"] - ynorm) / self.cfg["face_mask_softness"]))
        m = self.mask
        self.skin_mean = neutral_skin[m].reshape(-1).astype(np.float32)
        self.skin_lower = np.repeat(lower[m], 3).astype(np.float32)
        self.lip_open = lip_open[m].reshape(-1).astype(np.float32)
        self.eye_close = eye_close[m].reshape(-1).astype(np.float32)
        self.tongue_mean = neutral_tongue.reshape(-1).astype(np.float32)

        skin_names = _names(skin_bs["poseNames"])
        tongue_names = _names(tongue_bs["poseNames"])
        if skin_names[0] != "neutral" or tongue_names[0] != "neutral":
            raise ValueError("poseNames[0] must be the neutral pose")
        self.skin_names = [arkit_name(n) for n in skin_names[1:]]
        if sorted(self.skin_names) != sorted(ARKIT_NAMES):
            raise ValueError("the skin blendshapes are not exactly the 52 ARKit shapes")
        self.tongue_names = [tongue_name(n) for n in tongue_names[1:]]
        self.skin_solver = BlendshapeSolver.build(
            self.skin_names, skin_bs["neutral"], np.stack([skin_bs[n] for n in skin_names[1:]]), skin_par, mask=self.mask)
        self.tongue_solver = BlendshapeSolver.build(
            self.tongue_names, tongue_bs["neutral"], np.stack([tongue_bs[n] for n in tongue_names[1:]]), tongue_par)
        # Kept for the lip-gap measurement on Mark's own face (5:4:15f).
        self._skin_bs_full = (skin_bs["neutral"], skin_bs)

    def _check_emotion(self, emotion: dict[str, float] | None) -> np.ndarray:
        """The explicit emotion strengths in the model's order (defaults where not given)."""
        explicit = np.asarray(self.info["params"]["default_emotion"], np.float32).copy()
        for name, s in (emotion or {}).items():
            if name not in self.emotions:
                raise ValueError(f"unknown emotion {name!r}; one of {', '.join(self.emotions)}")
            if not 0.0 <= s <= 1.0:
                raise ValueError(f"emotion strength must be in 0..1, got {name}={s}")
            explicit[self.emotions.index(name)] = s
        return explicit

    # -- reconstruction ------------------------------------------------------------------------------

    def _animate_skin(self, delta: np.ndarray, dt: float) -> np.ndarray:
        """AnimatorSkin (5:4:15e): masked skin positions per frame from masked vertex deltas."""
        c = self.cfg
        step1 = (c["skin_strength"] * delta + self.eye_close[None] * (-c["eyelid_open_offset"] + 0.0 * c["blink_strength"])
                 + self.lip_open[None] * c["lip_open_offset"])
        lower = _smooth(step1, c["lower_face_smoothing"], dt)
        upper = _smooth(step1, c["upper_face_smoothing"], dt)
        m = self.skin_lower[None]
        return (self.skin_mean[None] + upper * c["upper_face_strength"] * (1.0 - m)
                + lower * c["lower_face_strength"] * m)

    def _animate_tongue(self, delta: np.ndarray) -> np.ndarray:
        c = self.cfg
        pose = self.tongue_mean[None] + delta * c["tongue_strength"]
        pose = pose.reshape(len(delta), -1, 3)
        pose[:, :, 1] += c["tongue_height_offset"]
        pose[:, :, 2] += c["tongue_depth_offset"]
        return pose.reshape(len(delta), -1)

    def _solve(self, skin: np.ndarray, tongue: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
        self.skin_solver.reset()
        self.tongue_solver.reset()
        return (np.stack([self.skin_solver.solve(p) for p in skin]),
                np.stack([self.tongue_solver.solve(p) for p in tongue]))

    # -- the lips (5:4:15f) --------------------------------------------------------------------------

    def lip_gap(self, skin_weights: np.ndarray, half_width: float = 1.2, bins: int = 6) -> np.ndarray:
        """Per frame, how far Mark's own ARKit face, posed by the weights, is from fully closed lips (5:4:15f):
        across the middle of the mouth (|x| < half_width cm, in `bins` strips), the largest over the strips of
        the smallest distance between an upper-lip and a lower-lip vertex, in Mark's units (cm). Mark's
        neutral reads about 0.03; near zero is closed across the whole middle of the mouth."""
        upper, lower = self._lip_vertices()
        neutral, bs = self._skin_bs_full
        idx = np.concatenate([upper, lower])
        raw = _names(bs["poseNames"])[1:]
        D = np.stack([bs[n][idx] for n in raw])  # (P, k, 3)
        order = [self.skin_names.index(arkit_name(n)) for n in raw]
        pos = neutral[idx][None] + np.einsum("fp,pkc->fkc", skin_weights[:, order], D)
        u, lo = pos[:, : len(upper)], pos[:, len(upper):]
        edges = np.linspace(-half_width, half_width, bins + 1)
        gaps = []
        for a, b in zip(edges[:-1], edges[1:]):
            iu = (neutral[upper, 0] >= a) & (neutral[upper, 0] < b)
            il = (neutral[lower, 0] >= a) & (neutral[lower, 0] < b)
            if iu.any() and il.any():
                d = np.linalg.norm(u[:, iu][:, :, None, :] - lo[:, il][:, None, :, :], axis=-1)
                gaps.append(d.min(axis=(1, 2)))
        return np.max(np.stack(gaps), axis=0)

    def _lip_vertices(self) -> tuple[np.ndarray, np.ndarray]:
        """Mark's lips around the middle of the mouth (|x| < 1.5, 151 < y < 154, z > 4.5 cm): the lower lip is
        what `jawOpen` carries (over 80% of its largest move), the upper lip what it hardly moves (under 10%)."""
        neutral, bs = self._skin_bs_full
        d = np.linalg.norm(bs["jawOpen"], axis=1)
        band = (np.abs(neutral[:, 0]) < 1.5) & (neutral[:, 1] > 151.0) & (neutral[:, 1] < 154.0) & (neutral[:, 2] > 4.5)
        lower = np.flatnonzero(band & (d > 0.8 * d.max()))
        upper = np.flatnonzero(band & (d < 0.1 * d.max()))
        if not len(upper) or not len(lower):
            raise RuntimeError("lip vertices not found on the Mark face")
        return upper, lower


class Audio2Face(_MarkFace):
    """Audio2Face-3D v2.3 Mark (regression) loaded for CPU inference and the ARKit and tongue solves (5:4:15e)."""

    version = "v2.3"
    model_id = MODEL_ID

    def __init__(self, d: Path | None = None, threads: int = 0):
        d = d or model_dir(self.version)
        self._open(d, threads)
        self.info = json.loads((d / "network_info.json").read_text())
        self.cfg = json.loads((d / "model_config.json").read_text())["config"]
        p = self.info["params"]
        self.emotions: list[str] = list(p["explicit_emotions"])
        self.n_skin, self.n_tongue = p["num_shapes_skin"], p["num_shapes_tongue"]
        self.n_jaw, self.n_eyes = p["result_jaw_size"], p["result_eyes_size"]

        emo = _npz(d / "implicit_emo_db.npz")
        shots = _names(emo["emo_spec_names"])
        si = shots.index(self.cfg["source_shot"])
        frame = int(self.cfg["source_frame"])
        if not 0 <= frame < int(emo["emo_spec_size"][si]):
            raise ValueError("source_frame out of range")
        self.implicit = emo["emo_db"][int(emo["emo_spec_start"][si]) + frame].astype(np.float32)

        md = _npz(d / "model_data.npz")
        skin_bs = _npz(d / "bs_skin.npz")
        tongue_bs = _npz(d / "bs_tongue.npz")
        skin_par = json.loads((d / "bs_skin_config.json").read_text())["blendshape_params"]
        tongue_par = json.loads((d / "bs_tongue_config.json").read_text())["blendshape_params"]
        self._setup_face(md["shapes_mean_skin"].astype(np.float32), md["lip_open_pose_delta"],
                         md["eye_close_pose_delta"], md["shapes_mean_tongue"], skin_bs, tongue_bs, skin_par, tongue_par)
        m = self.mask
        self.skin_pca = md["shapes_matrix_skin"][:, m].reshape(self.n_skin, -1).astype(np.float32)
        self.tongue_pca = md["shapes_matrix_tongue"].reshape(self.n_tongue, -1).astype(np.float32)

    # -- inference -----------------------------------------------------------------------------------

    def emotion_vector(self, emotion: dict[str, float] | None) -> np.ndarray:
        """The 26 emotion inputs: 16 implicit values of the source shot, then the 10 explicit strengths."""
        return np.concatenate([self.implicit, self._check_emotion(emotion)]).astype(np.float32)

    def infer(self, wins: np.ndarray, emo: np.ndarray, batch: int = 1) -> np.ndarray:
        out = []
        e = emo[None, None, :]
        for i in range(0, len(wins), batch):
            w = wins[i:i + batch, None, :]
            out.append(self.session.run(["result"], {"input": w, "emotion": np.repeat(e, len(w), 0)})[0][:, 0])
        return np.concatenate(out)

    # -- reconstruction ------------------------------------------------------------------------------

    def skin_poses(self, coefs: np.ndarray, dt: float) -> np.ndarray:
        """Masked skin vertex positions per frame (AnimatorPcaReconstruction then AnimatorSkin, 5:4:15e)."""
        return self._animate_skin(coefs @ self.skin_pca, dt)

    def tongue_poses(self, coefs: np.ndarray) -> np.ndarray:
        return self._animate_tongue(coefs @ self.tongue_pca)

    # -- the whole driver ----------------------------------------------------------------------------

    def run(self, audio16k: np.ndarray, emotion: dict[str, float] | None = None, fps: int = FPS,
            seed: int | None = None) -> dict[str, Any]:
        t0 = time.perf_counter()
        wins = windows(audio16k, self.info, fps, float(self.cfg["input_strength"]))
        raw = self.infer(wins, self.emotion_vector(emotion))
        t1 = time.perf_counter()
        ns, nt = self.n_skin, self.n_tongue
        skin = self.skin_poses(raw[:, :ns], 1.0 / fps)
        tongue = self.tongue_poses(raw[:, ns:ns + nt])
        ws, wt = self._solve(skin, tongue)
        t2 = time.perf_counter()
        return {"skin": ws, "tongue": wt, "raw": raw, "seconds_infer": t1 - t0, "seconds_solve": t2 - t1}


def diffusion_frames(n_samples: int, info: dict[str, Any]) -> tuple[int, int, np.ndarray]:
    """The SDK's diffusion window progress (5:4:15e) for a clip of `n_samples` at the network's rate: the
    network's frame rate, the number of windows, and the sample each kept output frame stands for.
    Window `w` reads `buffer_len` samples from `w x stride - padding_left` (stride = buffer_len x
    num_frames_center / frames per window); of its frames per window (left truncate + centre + right truncate)
    the centre ones are kept, and kept frame `g` (counting over all windows) stands for sample
    `floor(g x buffer_len / frames per window) - padding_left + floor(buffer_len x left truncate / frames per
    window)`; frames before the clip's first sample are dropped, and windows run until a kept frame lands past
    its last."""
    p, ap = info["params"], info["audio_params"]
    L, nl, nc = ap["buffer_len"], p["num_frames_left_truncate"], p["num_frames_center"]
    F = nl + nc + p["num_frames_right_truncate"]
    rate = F * ap["samplerate"] // L
    target_ofs = (L * nl) // F

    def target(g):
        return (np.asarray(g) * L) // F - ap["padding_left"] + target_ofs

    n_windows = 0
    while target(n_windows * nc) < n_samples:
        n_windows += 1
    return rate, n_windows, target(np.arange(n_windows * nc))


class Audio2FaceDiffusion(_MarkFace):
    """Audio2Face-3D v3.0 (diffusion, multi-identity) for one identity, on the CPU (5:4:15e)."""

    version = "v3.0"
    model_id = MODEL_ID_V3

    def __init__(self, d: Path | None = None, threads: int = 0, identity: str = IDENTITY_V3):
        d = d or model_dir(self.version)
        self._open(d, threads)
        self.info = json.loads((d / "network_info.json").read_text())
        p = self.info["params"]
        if self.info["id"]["type"] != "diffusion":
            raise ValueError(f"{d / 'network_info.json'} is not a diffusion network")
        self.identity = identity
        self.identities: list[str] = list(p["identities"])
        if identity not in self.identities:
            raise ValueError(f"unknown identity {identity!r}; one of {', '.join(self.identities)}")
        self.cfg = json.loads((d / f"model_config_{identity}.json").read_text())["config"]
        self.emotions = list(p["emotions"])
        self.n_skin, self.n_tongue = p["skin_size"], p["tongue_size"]
        md = _npz(d / f"model_data_{identity}.npz")
        skin_bs = _npz(d / f"bs_skin_{identity}.npz")
        tongue_bs = _npz(d / f"bs_tongue_{identity}.npz")
        skin_par = json.loads((d / f"bs_skin_config_{identity}.json").read_text())["blendshape_params"]
        tongue_par = json.loads((d / f"bs_tongue_config_{identity}.json").read_text())["blendshape_params"]
        self._setup_face(md["neutral_skin"].astype(np.float32), md["lip_open_pose_delta"], md["eye_close_pose_delta"],
                         md["neutral_tongue"], skin_bs, tongue_bs, skin_par, tongue_par)
        self.skin_cols = (self.mask[:, None] * 3 + np.arange(3)[None]).reshape(-1)

    def emotion_vector(self, emotion: dict[str, float] | None) -> np.ndarray:
        """The 10 explicit emotion strengths (the diffusion model has no implicit emotion)."""
        return self._check_emotion(emotion)

    def infer(self, audio16k: np.ndarray, emo: np.ndarray, seed: int = 0) -> tuple[np.ndarray, np.ndarray]:
        """The network's kept frames over the whole clip and the sample each stands for (5:4:15e): windows in
        order, the GRU state carried from one to the next (zeros at the start), the identity one-hot, the
        emotion repeated over the centre frames, and fresh standard-normal noise per window from `seed`."""
        p, ap = self.info["params"], self.info["audio_params"]
        L, nl, nc = ap["buffer_len"], p["num_frames_left_truncate"], p["num_frames_center"]
        F = nl + nc + p["num_frames_right_truncate"]
        _, n_windows, targets = diffusion_frames(len(audio16k), self.info)
        pad_l = ap["padding_left"]
        padded = np.concatenate([np.zeros(pad_l, np.float32), audio16k.astype(np.float32),
                                 np.zeros(L + ap["padding_right"], np.float32)])
        strength = float(self.cfg["input_strength"])
        ident = np.zeros((1, len(self.identities)), np.float32)
        ident[0, self.identities.index(self.identity)] = 1.0
        emotion = np.repeat(emo[None, None, :].astype(np.float32), nc, axis=1)
        sess = self.session
        lat_shape = [d if isinstance(d, int) else 1 for d in sess.get_inputs()[3].shape]
        noise_shape = [1] + [int(d) for d in sess.get_inputs()[4].shape[1:]]
        latents = np.zeros(lat_shape, np.float32)
        rng = np.random.default_rng(seed)
        out = []
        for w in range(n_windows):
            s0 = (w * L * nc) // F  # in padded samples: the window starts w x stride - padding_left
            win = (padded[s0:s0 + L] * strength)[None].astype(np.float32)
            noise = rng.standard_normal(noise_shape, dtype=np.float32)
            pred, latents = sess.run(["prediction", "output_latents"], {
                "window": win, "identity": ident, "emotion": emotion, "input_latents": latents, "noise": noise})
            out.append(pred[0, nl:nl + nc])
        return np.concatenate(out), targets

    def run(self, audio16k: np.ndarray, emotion: dict[str, float] | None = None, fps: int = FPS,
            seed: int | None = 0) -> dict[str, Any]:
        """Network at its own rate (60 fps), the skin animator at that rate, then for each output frame at
        `fps` the network frame standing for the sample nearest its moment, solved to ARKit and tongue weights."""
        sr = self.info["audio_params"]["samplerate"]
        t0 = time.perf_counter()
        pred, targets = self.infer(audio16k, self.emotion_vector(emotion), 0 if seed is None else seed)
        t1 = time.perf_counter()
        rate = diffusion_frames(len(audio16k), self.info)[0]
        keep = targets >= 0
        pred, targets = pred[keep], targets[keep]
        ns, nt = self.n_skin, self.n_tongue
        skin = self._animate_skin(pred[:, :ns][:, self.skin_cols], 1.0 / rate)
        n = frame_count(len(audio16k), sr, fps)
        pick = np.abs(targets[None, :] - (np.arange(n) * sr / fps)[:, None]).argmin(axis=1)
        tongue = self._animate_tongue(pred[pick, ns:ns + nt])
        ws, wt = self._solve(skin[pick], tongue)
        t2 = time.perf_counter()
        return {"skin": ws, "tongue": wt, "raw": pred[pick], "seconds_infer": t1 - t0, "seconds_solve": t2 - t1}


def load_model(version: str | None = None, d: Path | None = None) -> _MarkFace:
    """The speech model of one option (5:4:15e), v2.3 by default."""
    v = model_version(version)
    return Audio2FaceDiffusion(d) if MODELS[v].diffusion else Audio2Face(d)


def _smooth(x: np.ndarray, smoothing: float, dt: float, degree: int = 2) -> np.ndarray:
    """The SDK's Interpolator: `degree` cascaded exponential stages with half-life `smoothing` seconds."""
    if smoothing <= 0:
        return x
    alpha = 1.0 - 0.5 ** (dt / smoothing)
    stages = [x[0].copy() for _ in range(degree + 1)]
    out = np.empty_like(x)
    for f in range(len(x)):
        stages[0] = x[f]
        for i in range(1, degree + 1):
            stages[i] = stages[i] + (stages[i - 1] - stages[i]) * alpha
        out[f] = stages[degree]
    return out


# ------------------------------------------------------------------------------------- stage and cache


def parse_emotions(items: list[str] | None) -> dict[str, float]:
    """`["joy=0.6", "amazement"]` -> {"joy": 0.6, "amazement": 1.0}; `neutral` (or nothing) is all zero."""
    out: dict[str, float] = {}
    for it in items or []:
        name, _, val = it.partition("=")
        name = name.strip().lower()
        if name == "neutral":
            continue
        out[name] = float(val) if val else 1.0
    return out


def speech_key(wav: Path, emotion: dict[str, float], model_digest: str, fps: int = FPS,
               model_id: str = MODEL_ID, seed: int | None = None) -> str:
    """The `speech` stage key (5:4:3a): the audio's bytes, the emotion, the model (its id and the bytes of its
    files), the diffusion noise seed (v3.0 only) and this source."""
    audio = hashlib.sha256(Path(wav).read_bytes()).hexdigest()
    emo = {k: round(float(v), 6) for k, v in sorted(emotion.items()) if v}
    return cache.stage_key("speech", {"audio": audio, "emotion": emo, "fps": fps},
                           upstream=[model_digest, source_hash()], provider="local", model=model_id, seed=seed)


def curves_from(result: dict[str, Any], names_skin: list[str], names_tongue: list[str], fps: int) -> dict[str, Any]:
    ws, wt = result["skin"], result["tongue"]
    by = {n: ws[:, i] for i, n in enumerate(names_skin)}
    names = list(ARKIT_NAMES) + list(names_tongue)
    cols = [by[n] for n in ARKIT_NAMES] + [wt[:, i] for i in range(len(names_tongue))]
    W = np.stack(cols, axis=1)
    return {
        "fps": fps,
        "names": names,
        "weights": [{n: round(float(v), 5) for n, v in zip(names, row)} for row in W],
    }


def generate(wav: Path, emotion: dict[str, float] | None = None, force: bool = False,
             model: _MarkFace | None = None, version: str | None = None, seed: int = 0) -> Path:
    """Bake (or reuse) the face curves of one dialogue wav with one model option (v2.3 unless `version`,
    `model` or `providers.toml` say otherwise); returns the cached `curves.json` (5:4:15e). `seed` seeds the
    diffusion model's noise and is ignored (and not keyed) for v2.3."""
    wav = Path(wav).resolve()
    emotion = emotion or {}
    version = model.version if model else model_version(version)
    spec = MODELS[version]
    d = model.dir if model else model_dir(version)
    if not model_available(d, version):
        raise FileNotFoundError(f"Audio2Face-3D {version} model files missing in {d}")
    seed_key = int(seed) if spec.diffusion else None
    key = speech_key(wav, emotion, model_hash(d, version), model_id=spec.id, seed=seed_key)
    out = cache.stage_dir("speech", key) / "curves.json"
    if cache.has("speech", key) and not force:
        return out
    m = model or load_model(version, d)
    m.emotion_vector(emotion)  # validate before the work
    x, sr = read_wav(wav)
    a16 = resample(x, sr, m.info["audio_params"]["samplerate"])
    t0 = time.perf_counter()
    res = m.run(a16, emotion, seed=seed_key)
    elapsed = time.perf_counter() - t0
    curves = curves_from(res, m.skin_names, m.tongue_names, FPS)
    seconds = len(x) / sr
    curves.update({
        "source": wav.name,
        "seconds": round(seconds, 4),
        "emotion": {k: v for k, v in sorted(emotion.items()) if v},
        "model": spec.id,
        "key": key,
        "rtf": round(elapsed / seconds, 4),
    })
    if seed_key is not None:
        curves["seed"] = seed_key
    dst = cache.prepare("speech", key)
    (dst / "curves.json").write_text(json.dumps(curves, separators=(",", ":")))
    cache.commit("speech", key)
    return out


def curves_model(path: Path) -> str:
    """The model option that baked a `curves.json` (v2.3 for curves that do not say)."""
    mid = json.loads(Path(path).read_text()).get("model", MODEL_ID)
    return next((v for v, s in MODELS.items() if s.id == mid), DEFAULT_MODEL)


def load_curves(path: Path) -> tuple[int, list[str], np.ndarray]:
    c = json.loads(Path(path).read_text())
    names = c["names"]
    return c["fps"], names, np.array([[f[n] for n in names] for f in c["weights"]], np.float32)


# --------------------------------------------------------------------------------------------- checks


def envelope(x: np.ndarray, sr: int, fps: int, n: int) -> np.ndarray:
    """RMS loudness of the audio around each frame's moment (one frame wide)."""
    half = int(sr / fps / 2)
    out = np.zeros(n)
    for i in range(n):
        c = int(round(i * sr / fps))
        seg = x[max(0, c - half): c + half]
        out[i] = float(np.sqrt(np.mean(seg ** 2))) if len(seg) else 0.0
    return out


def best_lag(a: np.ndarray, b: np.ndarray, max_lag: int = 6) -> int:
    """The lag (frames) of b against a that correlates best; positive means b comes later."""
    a = (a - a.mean()) / (a.std() + 1e-9)
    b = (b - b.mean()) / (b.std() + 1e-9)
    best, arg = -np.inf, 0
    for L in range(-max_lag, max_lag + 1):
        if L >= 0:
            v = float(np.mean(a[: len(a) - L] * b[L:]))
        else:
            v = float(np.mean(a[-L:] * b[: len(b) + L]))
        if v > best:
            best, arg = v, L
    return arg


CLOSED_CM = 0.08  # Mark's neutral reads ~0.04 cm on lip_gap; an open vowel reads 0.3 to 1.5


def checks(curves_path: Path, wav: Path, bilabials: list[tuple[float, str]] | None = None,
           model: Audio2Face | None = None) -> dict[str, Any]:
    """The speech checks of 5:4:15f from the curves alone: the best lag (frames, positive = face late) of the
    jaw opening and of Mark's lip gap against the audio's loudness envelope, and for each M, B or P at a
    given time (s, where the audio shows the closure), the smallest lip gap on Mark's face within one frame. The
    lips are measured on the Mark face of the model that baked the curves unless `model` is given."""
    fps, names, W = load_curves(curves_path)
    x, sr = read_wav(wav)
    env = envelope(x, sr, fps, len(W))
    out: dict[str, Any] = {"jaw_lag_frames": best_lag(env, W[:, names.index("jawOpen")])}
    if bilabials:
        m = model or load_model(curves_model(curves_path))
        gap = m.lip_gap(np.stack([W[:, names.index(n)] for n in m.skin_names], axis=1))
        out["lip_gap"] = gap
        out["gap_lag_frames"] = best_lag(env, gap)
        rows = []
        for t, label in bilabials:
            c = min(max(int(round(t * fps)), 0), len(W) - 1)
            lo, hi = max(0, c - 1), min(len(W), c + 2)
            g = lo + int(np.argmin(gap[lo:hi]))
            rows.append({"label": label, "time": t, "frame": g, "gap_cm": round(float(gap[g]), 4),
                         "closed": bool(gap[g] < CLOSED_CM)})
        out["bilabials"] = rows
    return out


def plot(curves_path: Path, wav: Path, out: Path, marks: list[tuple[float, str]] | None = None,
         lip_gap: np.ndarray | None = None) -> Path:
    """Mouth curves over the audio envelope as a PNG (Pillow only; 5:4:15f)."""
    from PIL import Image, ImageDraw

    fps, names, W = load_curves(curves_path)
    x, sr = read_wav(wav)
    n = len(W)
    env = envelope(x, sr, fps, n)
    env = env / (env.max() + 1e-9)
    series = [("jawOpen", (31, 119, 180)), ("mouthClose", (214, 39, 40)), ("mouthPressLeft", (44, 160, 44)),
              ("mouthPressRight", (152, 223, 138)), ("mouthFunnel", (148, 103, 189)), ("mouthPucker", (255, 127, 14))]
    Wd, Ht, L, R, T, B = 1600, 760 if lip_gap is not None else 620, 70, 190, 30, 60
    img = Image.new("RGB", (Wd, Ht), "white")
    g = ImageDraw.Draw(img)
    pw, ph = Wd - L - R, 520 - T
    X = lambda f: L + pw * f / max(1, n - 1)  # noqa: E731
    Y = lambda v: T + ph * (1 - v)  # noqa: E731
    # Waveform envelope, filled grey.
    for i in range(n - 1):
        g.polygon([(X(i), Y(0)), (X(i), Y(env[i])), (X(i + 1), Y(env[i + 1])), (X(i + 1), Y(0))], fill=(225, 225, 225))
    for s in np.arange(0, n / fps, 0.5):
        f = s * fps
        g.line([(X(f), T), (X(f), T + ph)], fill=(240, 240, 240))
        g.text((X(f) - 8, T + ph + 6), f"{s:.1f}s", fill="black")
    for i in range(n):
        g.line([(X(i), T + ph), (X(i), T + ph + 3)], fill=(150, 150, 150))
    for t, label in marks or []:
        g.line([(X(t * fps), T), (X(t * fps), T + ph)], fill=(120, 120, 120), width=1)
        g.text((X(t * fps) + 3, T + 2), label, fill=(80, 80, 80))
    for name, col in series:
        v = W[:, names.index(name)]
        g.line([(X(i), Y(float(v[i]))) for i in range(n)], fill=col, width=2)
    g.rectangle([L, T, L + pw, T + ph], outline="black")
    for k, (name, col) in enumerate([("audio envelope", (190, 190, 190))] + series):
        g.rectangle([L + pw + 15, T + 10 + 22 * k, L + pw + 35, T + 22 + 22 * k], fill=col)
        g.text((L + pw + 42, T + 10 + 22 * k), name, fill="black")
    for v in (0, 0.5, 1):
        g.text((L - 30, Y(v) - 6), f"{v:.1f}", fill="black")
    model = json.loads(Path(curves_path).read_text()).get("model", MODEL_ID).split("/")[-1]
    g.text((L, 6), f"{Path(wav).name}: {model} (Mark) -> ARKit, {fps} fps, {n} frames", fill="black")
    if lip_gap is not None:
        top, h = 560, 150
        gmax = max(0.5, float(np.percentile(lip_gap, 95)))
        Yg = lambda v: top + h * (1 - min(v, gmax) / gmax)  # noqa: E731
        g.rectangle([L, top, L + pw, top + h], outline="black")
        g.line([(X(i), Yg(float(lip_gap[i]))) for i in range(n)], fill=(0, 0, 0), width=2)
        g.text((L + pw + 15, top + 10), "lip gap on Mark", fill="black")
        g.text((L + pw + 15, top + 28), f"(0 to {gmax:.2f} cm)", fill="black")
        for t, label in marks or []:
            g.line([(X(t * fps), top), (X(t * fps), top + h)], fill=(160, 160, 160))
    out.parent.mkdir(parents=True, exist_ok=True)
    img.save(out)
    return out


# ------------------------------------------------------------------------------------------------ CLI


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="studio speech", description="dialogue wav -> ARKit face curves, Audio2Face-3D on the CPU (Bible 5:4:15e)")
    add_arguments(ap)
    return run_cli(ap.parse_args(argv))


def add_arguments(ap: argparse.ArgumentParser) -> None:
    ap.add_argument("wav", type=Path)
    ap.add_argument("--emotion", action="append", metavar="NAME[=STRENGTH]",
                    help="explicit emotion with a strength in 0..1 (repeatable); neutral by default")
    ap.add_argument("--model", choices=sorted(MODELS), default=None,
                    help="speech model option (default: providers.toml [speech] default, else v2.3)")
    ap.add_argument("--seed", type=int, default=0, help="diffusion noise seed (v3.0 only; part of the cache key)")
    ap.add_argument("--force", action="store_true", help="bake again even when the curves are cached")
    ap.add_argument("--plot", type=Path, help="also draw the mouth curves over the audio envelope to this PNG")
    ap.add_argument("--bilabials", metavar="T:LABEL,...",
                    help="times (s) of the line's M, B and P, e.g. 0.0:M,0.2:b; checks lip closure there (5:4:15f)")


def run_cli(a: argparse.Namespace) -> int:
    try:
        emotion = parse_emotions(a.emotion)
        out = generate(a.wav, emotion, force=a.force, version=getattr(a, "model", None), seed=getattr(a, "seed", 0))
    except (FileNotFoundError, ValueError) as e:
        print(f"studio speech: {e}", file=sys.stderr)
        return 2
    c = json.loads(out.read_text())
    print(f"curves: {out} ({c['model']}, {len(c['weights'])} frames at {c['fps']} fps, real-time factor {c.get('rtf')})")
    print(f"curve key: speech:{c['key'][:8]}")
    marks = [(float(t), lab) for t, _, lab in (it.partition(":") for it in a.bilabials.split(","))] if a.bilabials else None
    res = checks(out, a.wav, marks)
    print(f"against the loudness envelope: jawOpen best lag {res['jaw_lag_frames']} frames"
          + (f", lip gap best lag {res['gap_lag_frames']} frames" if "gap_lag_frames" in res else ""))
    for r in res.get("bilabials", []):
        print(f"  {r['label']:>9} at {r['time']:.2f}s: lip gap {r['gap_cm']:.3f} cm (frame {r['frame']}) "
              f"{'closed' if r['closed'] else 'OPEN'}")
    if a.plot:
        print(f"plot: {plot(out, a.wav, a.plot, marks, res.get('lip_gap'))}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
