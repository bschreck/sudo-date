"""Per-control gain calibration between the speech model's face and a character's ARKit rig.

Implements 5:4:15k. Pure numpy (no bpy): the character's shape keys come from `blender/facecal.py` as an
`.npz` (basis, deltas, lip vertices); the speech model's reference face is Mark's ARKit face in `bs_skin.npz`
(5:4:15e, 5:4:15f). Both are measured the same way, relative to each face's own size (the distance between
the two eyes, taken as the centroids of the eyeBlink keys' motion), and a gain per control (with an exponent
where a straight gain does not fit) maps the model's curve values onto the rig's so the same curve gives the
same lip aperture, or the same motion of the moving region, on both faces.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path

import numpy as np

# The controls whose effect is a lip aperture, fitted on the aperture they open (pairs move together).
APERTURE = {
    "jawOpen": ("jawOpen",),
    "mouthFunnel": ("mouthFunnel",),
    "mouthLowerDown": ("mouthLowerDownLeft", "mouthLowerDownRight"),
    "mouthUpperUp": ("mouthUpperUpLeft", "mouthUpperUpRight"),
}
# Controls fitted on the mean motion of the region they move (a straight gain for a plain shape key).
MOTION = ("mouthStretch", "mouthSmile", "mouthPucker", "mouthShrugUpper", "mouthShrugLower", "mouthRollUpper",
          "mouthRollLower", "mouthDimple", "mouthFrown", "mouthPress", "mouthLeft", "mouthRight", "jawLeft",
          "jawRight", "jawForward", "browInnerUp", "browOuterUp", "browDown", "cheekSquint", "cheekPuff",
          "noseSneer", "eyeSquint", "eyeWide")
# Never calibrated here: blinks and eye turns are the eye layer's own (5:4:15i), mouthClose follows jawOpen
# (ARKit's sealed pair, 5:4:15j), the tongue's controls are built to the model's tongue (5:4:15g).
VALUES = tuple(round(0.05 * i, 2) for i in range(1, 21))  # key values measured, 0.05 to 1
GAIN_RANGE = (0.1, 3.0)
EXP_RANGE = (0.4, 2.5)
STRIP_HALF = 0.17  # strips across |x| < 0.17 inter-ocular distances: Mark's 1.2 cm of 5:4:15f
BINS = 6


@dataclass
class FaceData:
    """A face's neutral, its control deltas and its lips (upper: what `jawOpen` hardly moves)."""

    name: str
    basis: np.ndarray  # (V, 3)
    deltas: dict[str, np.ndarray]  # control -> (V, 3)
    upper: np.ndarray
    lower: np.ndarray
    lateral: int = 0  # the axis across the face
    iod: float = 0.0
    xc: float = 0.0
    strips: list[tuple[np.ndarray, np.ndarray]] = field(default_factory=list)
    # keys the rig drives from a control (e.g. ada_wrap10's `<name>_ease`, 5:4:15m): driven key ->
    # (control, control values, the driven key's values there), sampled from the rig's own drivers
    driven: dict[str, tuple[str, np.ndarray, np.ndarray]] = field(default_factory=dict)

    def __post_init__(self):
        self.iod = inter_ocular(self.basis, self.deltas)
        lips = np.concatenate([self.upper, self.lower])
        self.xc = float(np.median(self.basis[lips, self.lateral]))
        edges = self.xc + np.linspace(-STRIP_HALF, STRIP_HALF, BINS + 1) * self.iod
        x = self.basis[:, self.lateral]
        for a, b in zip(edges[:-1], edges[1:]):
            iu = self.upper[(x[self.upper] >= a) & (x[self.upper] < b)]
            il = self.lower[(x[self.lower] >= a) & (x[self.lower] < b)]
            if len(iu) and len(il):
                self.strips.append((iu, il))
        if not self.strips:
            raise ValueError(f"{self.name}: no lip vertices across the middle of the mouth")


def inter_ocular(basis: np.ndarray, deltas: dict[str, np.ndarray]) -> float:
    """Face size: the distance between the two eyes, each the motion-weighted centroid of its blink key
    (vertices moving at least 0.3 of the key's largest move)."""

    def centre(d):
        w = np.linalg.norm(d, axis=1)
        w = np.where(w > 0.3 * w.max(), w, 0.0)
        return (basis * w[:, None]).sum(0) / w.sum()

    return float(np.linalg.norm(centre(deltas["eyeBlinkLeft"]) - centre(deltas["eyeBlinkRight"])))


def pose(face: FaceData, w: dict[str, float]) -> np.ndarray:
    """The face posed by control values, with every key the rig drives from them (its drivers' response)."""
    P = face.basis.copy()
    for k, v in w.items():
        if v and k in face.deltas:
            P += v * face.deltas[k]
    for dk, (ctrl, xs, ys) in face.driven.items():
        v = w.get(ctrl, 0.0)
        if v and dk in face.deltas:
            P += float(np.interp(v, xs, ys)) * face.deltas[dk]
    return P


def aperture(face: FaceData, w: dict[str, float]) -> float:
    """The lip opening in inter-ocular distances: over strips across the middle of the mouth, the mean of the
    smallest distance between an upper-lip and a lower-lip vertex (the strips of 5:4:15f, averaged)."""
    P = pose(face, w)
    g = [np.linalg.norm(P[iu][:, None] - P[il][None], axis=-1).min() for iu, il in face.strips]
    return float(np.mean(g)) / face.iod


def motion(face: FaceData, keys: tuple[str, ...], v: float = 1.0) -> float:
    """How far a control at value v moves its region, in inter-ocular distances: the mean move of the
    vertices that move at least half the largest move of its own key at 1 (both sides of a pair together),
    with the keys the rig drives from it (so an eased response counts as the rig plays it)."""
    d1 = np.linalg.norm(sum(face.deltas[k] for k in keys), axis=1)
    region = d1 >= 0.5 * d1.max()
    d = np.linalg.norm(pose(face, {k: v for k in keys}) - face.basis, axis=1)
    return float(d[region].mean()) / face.iod


def fit_curve(v: np.ndarray, u: np.ndarray) -> tuple[float, float]:
    """Fit u = gain * v ** exponent by least squares in log space; the exponent is kept at 1 when a straight
    gain fits as well (within 3 % of the curve's rms error, or within 0.1 of 1)."""
    v, u = np.asarray(v, float), np.asarray(u, float)
    ok = (v > 0) & (u > 0)
    v, u = v[ok], u[ok]
    if len(v) == 0:
        return 1.0, 1.0
    lin = float((u * v).sum() / (v * v).sum())
    if len(v) < 3:
        return lin, 1.0
    p, lg = np.polyfit(np.log(v), np.log(u), 1)
    p = float(np.clip(p, *EXP_RANGE))
    g = float(np.exp(np.mean(np.log(u) - p * np.log(v))))
    err_lin = float(np.sqrt(np.mean((lin * v - u) ** 2)))
    err_pow = float(np.sqrt(np.mean((g * v ** p - u) ** 2)))
    if abs(p - 1) < 0.1 or err_lin <= 1.03 * err_pow:
        return lin, 1.0
    return g, p


def match_values(src: np.ndarray, dst: np.ndarray, grid: np.ndarray) -> np.ndarray:
    """For each source measurement, the value on the destination's grid giving the same measurement
    (the destination made monotone, linearly interpolated; NaN past its largest)."""
    d = np.maximum.accumulate(dst)
    out = np.full(len(src), np.nan)
    for i, s in enumerate(src):
        if s <= d[0]:
            out[i] = grid[0] * s / d[0] if d[0] > 0 else 0.0
        elif s <= d[-1]:
            j = int(np.searchsorted(d, s))
            lo, hi = d[j - 1], d[j]
            out[i] = grid[j - 1] + (grid[j] - grid[j - 1]) * ((s - lo) / (hi - lo) if hi > lo else 0.0)
    return out


def calibrate(src: FaceData, dst: FaceData, top: dict[str, float] | None = None) -> dict[str, dict]:
    """Gains taking the source face's curve values to the destination's: per aperture control, the key
    value on the destination opening the lips as far (relative to face size) as each source value does,
    fitted as gain x value ** exponent over the values up to the largest the curves use (`top`, default 1);
    per motion control the same fit on the mean move of the region it moves. Returns control -> {gain, exponent, how, rows}."""
    out: dict[str, dict] = {}
    grid = np.array((0.0,) + VALUES)
    ext = np.linspace(0.0, 2.0, 81)  # destination values may go past 1 (a shape key extrapolates)
    for name, keys in APERTURE.items():
        if not all(k in src.deltas and k in dst.deltas for k in keys):
            continue
        rest_s, rest_d = aperture(src, {}), aperture(dst, {})
        sa = np.array([aperture(src, {k: v for k in keys}) - rest_s for v in grid])
        da = np.array([aperture(dst, {k: v for k in keys}) - rest_d for v in ext])
        vmax = max((top or {}).get(k, 1.0) for k in keys)
        use = (grid > 0) & (grid <= max(0.2, vmax + 0.1)) & (sa > 0.005)
        u = match_values(sa[use], da, ext)
        ok = ~np.isnan(u)
        if ok.sum() < 2:  # over the values the curves use it hardly parts the lips: fit its motion instead
            continue
        g, p = fit_curve(grid[use][ok], u[ok])
        g = float(np.clip(g, *GAIN_RANGE))
        rows = [(float(v), round(float(a), 4), round(float(b), 4)) for v, a, b in
                zip(grid[1::4], sa[1::4], [aperture(dst, {k: g * v ** p for k in keys}) - rest_d for v in grid[1::4]])]
        for k in keys:
            out[k] = {"gain": round(g, 3), "exponent": round(p, 3), "how": "aperture", "rows": rows}
    stems = MOTION + tuple(n for n in APERTURE if not all(k in out for k in APERTURE[n]))
    for stem in stems:
        keys = tuple(k for k in dst.deltas if k.startswith(stem) and k in src.deltas and k not in out)
        if not keys:
            continue
        # the source's motion at each value matched on the destination's response (a straight gain for
        # plain shape keys, a curve where the rig eases a key)
        sm = np.array([motion(src, keys, v) for v in grid])
        dm = np.array([motion(dst, keys, v) for v in ext])
        vmax = max((top or {}).get(k, 1.0) for k in keys)
        use = (grid > 0) & (grid <= max(0.2, vmax + 0.1))
        u = match_values(sm[use], dm, ext)
        ok = ~np.isnan(u)
        if ok.sum() >= 2:
            g, p = fit_curve(grid[use][ok], u[ok])
        else:
            g, p = (sm[-1] / dm[40] if dm[40] > 0 else 1.0), 1.0
        g = float(np.clip(g, *GAIN_RANGE))
        rows = [(float(v), round(float(a), 4), round(motion(dst, keys, g * v ** p), 4)) for v, a in zip(grid[1::4], sm[1::4])]
        for k in keys:
            out[k] = {"gain": round(g, 3), "exponent": round(p, 3), "how": "motion", "rows": rows}
    if "jawOpen" in out:  # the sealed pair keeps pace with the jaw (5:4:15j)
        out["mouthClose"] = {**out["jawOpen"], "how": "follows jawOpen"}
    return out


def gains_table(cal: dict[str, dict]) -> dict[str, float | list[float]]:
    """The recipe's `face.gains`: a gain, or [gain, exponent] where the exponent is not 1."""
    return {k: (c["gain"] if c["exponent"] == 1.0 else [c["gain"], c["exponent"]]) for k, c in sorted(cal.items())}


def apply_gains(w: dict[str, float], gains: dict[str, float | list[float] | tuple[float, float]] | None) -> dict[str, float]:
    """One frame of controls through the rig's gains: v -> gain x v ** exponent (v >= 0). `mouthClose`
    scales with whatever `jawOpen` was scaled by, so ARKit's sealed pair stays sealed (5:4:15j)."""
    if not gains:
        return w
    out = dict(w)
    for k, v in w.items():
        if k == "mouthClose" or k not in gains or v <= 0:
            continue
        g = gains[k]
        gain, p = (float(g), 1.0) if isinstance(g, (int, float)) else (float(g[0]), float(g[1]))
        out[k] = gain * v ** p
    if "mouthClose" in w and w["mouthClose"] > 0:
        if w.get("jawOpen", 0.0) > 1e-6:
            out["mouthClose"] = w["mouthClose"] * out["jawOpen"] / w["jawOpen"]
        elif "mouthClose" in gains:
            g = gains["mouthClose"]
            out["mouthClose"] = w["mouthClose"] * (float(g) if isinstance(g, (int, float)) else float(g[0]))
    return out


def line_aperture(src: FaceData, dst: FaceData, frames: list[dict[str, float]], gains: dict | None) -> tuple[np.ndarray, np.ndarray]:
    """Per curve frame, the lip aperture (inter-ocular distances, over each face's rest) on the source
    face from the raw curves and on the destination through the gains: the check that the whole line, not
    only each control alone, opens the mouth alike."""
    rs, rd = aperture(src, {}), aperture(dst, {})
    a = np.array([aperture(src, w) - rs for w in frames])
    b = np.array([aperture(dst, apply_gains(w, gains)) - rd for w in frames])
    return a, b


def trim_jaw(src: FaceData, dst: FaceData, frames: list[dict[str, float]], gains: dict, open_min: float = 0.03,
             lo: float = 0.5, hi: float = 2.5) -> tuple[dict, float]:
    """The controls fitted one by one do not add up to the same mouth: the destination's other lip keys can
    close what its jaw opens (ada_wrap10's rolls and shrugs press the lips together, 5:4:15m). So the
    `jawOpen` gain (and `mouthClose`'s with it) is scaled by the factor, in [lo, hi], that makes the line's
    median aperture over its open frames (the model's over `open_min`) the model's own. Returns the trimmed
    gains and the factor."""
    rs, rd = aperture(src, {}), aperture(dst, {})
    a = np.array([aperture(src, w) - rs for w in frames])
    sel = a > open_min
    if not sel.any() or "jawOpen" not in gains:
        return gains, 1.0

    def scaled(f):
        g = dict(gains)
        for k in ("jawOpen", "mouthClose"):
            if k in g:
                v = g[k]
                g[k] = round(float(v) * f, 3) if isinstance(v, (int, float)) else [round(float(v[0]) * f, 3), v[1]]
        return g

    def ratio(f):
        g = scaled(f)
        b = np.array([aperture(dst, apply_gains(w, g)) - rd for w, s in zip(frames, sel) if s])
        return float(np.median(b / a[sel]))

    if ratio(hi) < 1.0:
        f = hi
    elif ratio(lo) > 1.0:
        f = lo
    else:
        x0, x1 = lo, hi
        for _ in range(14):
            m = 0.5 * (x0 + x1)
            x0, x1 = (m, x1) if ratio(m) < 1.0 else (x0, m)
        f = 0.5 * (x0 + x1)
    return scaled(round(f, 3)), round(f, 3)


# ---------------------------------------------------------------------------------------- the two faces


def mark_face(model=None) -> FaceData:
    """The speech model's reference face (5:4:15f): Mark's 52 ARKit shapes from `bs_skin.npz` (cm; x across,
    y up), lips as `Audio2Face._lip_vertices` finds them."""
    from . import speech

    m = model or speech.Audio2Face()
    neutral, bs = m._skin_bs_full
    raw = speech._names(bs["poseNames"])[1:]
    deltas = {speech.arkit_name(n): np.asarray(bs[n], float) for n in raw}
    up, lo = m._lip_vertices()
    return FaceData("mark", np.asarray(neutral, float), deltas, up, lo, lateral=0)


def rig_face(npz: Path, name: str = "rig") -> FaceData:
    """A character's head as exported by `blender/facecal.export`: basis, deltas, and its lips (the
    `wrap_lips` group, upper and lower told apart by `jawOpen`'s pull as in 5:4:18c)."""
    z = np.load(npz, allow_pickle=False)
    names = [str(n) for n in z["names"]]
    D = z["deltas"].astype(float)
    deltas = {n: D[i] for i, n in enumerate(names)}
    basis = z["basis"].astype(float)
    lips = z["lips"]
    up_axis = int(z["up_axis"]) if "up_axis" in z else 2
    drop = -deltas["jawOpen"][lips, up_axis]
    upper = lips[drop < 0.5 * np.percentile(drop, 95)]
    lower = np.setdiff1d(lips, upper)
    driven = {}
    if "driven_names" in z:
        for i, dk in enumerate(str(n) for n in z["driven_names"]):
            driven[dk] = (str(z["driven_by"][i]), z["driven_x"].astype(float), z["driven_y"][i].astype(float))
    return FaceData(name, basis, deltas, upper, lower, lateral=0, driven=driven)


def report(cal: dict[str, dict]) -> str:
    lines = []
    for k, c in sorted(cal.items(), key=lambda kv: (kv[1]["how"], kv[0])):
        curve = f"{c['gain']:.3f}" + ("" if c["exponent"] == 1.0 else f" x v^{c['exponent']:.2f}")
        lines.append(f"  {k:<22} {c['how']:<16} {curve}")
    return "\n".join(lines)

