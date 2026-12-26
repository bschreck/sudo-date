"""The standard ARKit face rig on the wrapped head: the 52 ARKit blendshapes plus eye and tongue controls.

Implements 5:4:15a, 5:4:15d and 5:4:15g (on the wrap of 5:4:7k; settings `wrap.arkit`, variants.Arkit). Used only by
`blender_wrap.build` in its own `bpy` process, and only when the wrap variant sets `arkit`, so the 5:4:7k key set of
the wraps before it is untouched.

  1. MakeHuman's CC0 faceunits01 pack (52 `.target` files drawn on the MPFB base mesh, installed under the studio's
     MPFB user data, `.cache/mpfb_user/data/targets/faceunits/`) is loaded on the MPFB base by MPFB's own
     FaceService, where the bundled face units are loaded; each target goes through the same stylisation (its eye
     helpers held at rest, so an eyeLook target does not move the stylised eye sockets) and becomes the unit
     `fu_<name>`, warped, subdivided and displaced like every other face unit
  2. each ARKit key is a composite over units (default `{fu_<name>: 1}`; `eyeBlinkLeft/Right` take the kit blink's
     side, see VIEWS / variants.Arkit), so it gets the composites' correctives: corner holds, inner-lip guard, unfold,
     eyeball keep-out, mouth bag push
  3. `mouthClose` is rebuilt so `jawOpen + mouthClose` seals the lips (seal_close)
  4. the jaw, teeth, tongue and cavity follow MPFB's helpers under each key (a rigid fit of the lower-teeth helper,
     an affine fit of the tongue helper); the tongue has the speech driver's 16 tongue controls as its own keys
     (tongue_poses); the eyeballs turn by drivers from the eyeLook keys, by the angle MPFB's eye helpers turn
  5. the rest can be the relaxed `neutral` (fold_key); the 5:4:7k names are saved as ARKit mixes (`face_views`)
"""

from __future__ import annotations

import json
import math

import bpy
import numpy as np

from ..variants import ARKIT_NAMES, TONGUE_CONTROLS

# The 5:4:7k key names as mixes of the ARKit keys (5:4:15a: derived views, not a separate rig). Tuned by eye on
# ada_wrap9's sheet (see Bible 5:4:15g).
VIEWS: dict[str, dict[str, float]] = {
    "neutral": {},
    "rest_smile": {"mouthSmileLeft": 0.55, "mouthSmileRight": 0.55},
    "blink": {"eyeBlinkLeft": 1.0, "eyeBlinkRight": 1.0},
    "brows_up": {"browInnerUp": 1.0, "browOuterUpLeft": 1.0, "browOuterUpRight": 1.0},
    "smile": {"mouthSmileLeft": 1.0, "mouthSmileRight": 1.0, "cheekSquintLeft": 0.6, "cheekSquintRight": 0.6, "eyeSquintLeft": 0.3, "eyeSquintRight": 0.3},
    "viseme_A": {"jawOpen": 0.3, "mouthLowerDownLeft": 0.25, "mouthLowerDownRight": 0.25},
    "viseme_E": {"jawOpen": 0.12, "mouthStretchLeft": 0.45, "mouthStretchRight": 0.45, "mouthSmileLeft": 0.2, "mouthSmileRight": 0.2},
    "viseme_O": {"jawOpen": 0.15, "mouthFunnel": 0.6, "mouthPucker": 0.5},
    "viseme_M": {"mouthPressLeft": 0.5, "mouthPressRight": 0.5},
    "viseme_F": {"mouthRollLower": 0.6, "mouthUpperUpLeft": 0.25, "mouthUpperUpRight": 0.25, "jawOpen": 0.04},
}
# mouth keys that get the inner-lip guard (an inner lip never below the visible lip in front of it; not the jaw
# keys, where it held the inner lower lip up as a pink tab over the chin)
GUARD = [n for n in ARKIT_NAMES if n.startswith("mouth")]
# the eyeballs' turn per eyeLook key at 1 is MPFB's helper turn (about 25 degrees in and out); `eye_gain` scales it


def load_units(h) -> list[str]:
    """Load the 52 ARKit targets on the MPFB base `h` (zero weight) with MPFB's FaceService; their names."""
    from mpfb.services.faceservice import ARKIT_FACEUNITS, FaceService

    if not FaceService.is_faceunits01_installed():
        raise SystemExit("wrap: MakeHuman's faceunits01 pack is not installed under .cache/mpfb_user/data/targets/faceunits (5:4:15g)")
    FaceService.load_targets(h, load_microsoft_visemes=False, load_meta_visemes=False, load_arkit_faceunits=True)
    have = {kb.name for kb in h.data.shape_keys.key_blocks}
    names = [n for n in ARKIT_FACEUNITS if n in have]
    if tuple(names) != tuple(ARKIT_NAMES):
        raise SystemExit(f"wrap: faceunits01 loaded {len(names)} of the 52 ARKit targets")
    return names


def unit_deltas(K: dict, names: list[str], g: dict, stylise, rest: np.ndarray) -> dict[str, np.ndarray]:
    """`fu_<name>`: each ARKit target's motion in the stylised shape (its absolute shape stylised, minus the stylised
    rest), the eye helpers held at rest for the stylisation (its socket scaling is centred on them)."""
    eyes = np.concatenate([g["helper-l-eye"], g["helper-r-eye"]])
    out = {}
    for n in names:
        v = K[n].copy()
        v[eyes] = K["Basis"][eyes]
        out["fu_" + n] = stylise(v) - rest
    return out


def kabsch(X0: np.ndarray, X1: np.ndarray):
    """Rigid (R, t) with X1 ~ X0 @ R.T + t."""
    c0, c1 = X0.mean(0), X1.mean(0)
    U, _, Vt = np.linalg.svd((X0 - c0).T @ (X1 - c1))
    d = np.sign(np.linalg.det(Vt.T @ U.T))
    R = Vt.T @ np.diag([1.0, 1.0, d]) @ U.T
    return R, c1 - R @ c0


def affine(X0: np.ndarray, X1: np.ndarray):
    """Affine (A, t) with X1 ~ X0 @ A.T + t (least squares)."""
    H = np.hstack([X0, np.ones((len(X0), 1))])
    S, *_ = np.linalg.lstsq(H, X1, rcond=None)
    return S[:3].T, S[3]


def eye_turns(K: dict, names: list[str], g: dict) -> dict[str, tuple[str, float, float]]:
    """Per eyeLook key: (side L/R, yaw, pitch) in radians of MPFB's eye helper under it (yaw about +z, pitch about +x,
    the gaze -y); the kit eyeballs are separate objects, so they turn by drivers (see eye_drivers)."""
    out = {}
    for n in names:
        if not n.startswith("eyeLook"):
            continue
        s = "l" if n.endswith("Left") else "r"
        R, _ = kabsch(K["Basis"][g[f"helper-{s}-eye"]], K[n][g[f"helper-{s}-eye"]])
        gz = R @ np.array([0.0, -1.0, 0.0])
        out[n] = (s.upper(), math.atan2(gz[0], -gz[1]), -math.asin(max(-1.0, min(1.0, gz[2]))))
    return out


def _key_var(fc, name: str, key_id, kb: str):
    v = fc.driver.variables.new()
    v.name = name
    v.targets[0].id_type = "KEY"
    v.targets[0].id = key_id
    v.targets[0].data_path = f'key_blocks["{kb}"].value'
    return v


def eye_drivers(eye_objs: list, turns: dict, key_id, gain: float) -> dict:
    """Each kit eyeball (and its cornea) turns about its centre by the eyeLook keys of its side: world yaw on the
    Euler z, pitch added to its rest Euler x (rotation order XYZ, so both are about world axes)."""
    info = {}
    for o in eye_objs:
        side = "L" if o.matrix_world.translation.x > 0 else "R"
        o.rotation_mode = "XYZ"
        rx0, rz0 = float(o.rotation_euler[0]), float(o.rotation_euler[2])
        mine = {k: v for k, v in turns.items() if v[0] == side}
        for axis, idx, base in (("pitch", 0, rx0), ("yaw", 2, rz0)):
            fc = o.driver_add("rotation_euler", idx)
            terms = []
            for j, (k, (_, yaw, pitch)) in enumerate(mine.items()):
                a = (pitch if axis == "pitch" else yaw) * gain
                if abs(a) < 1e-4:
                    continue
                _key_var(fc, f"k{j}", key_id, k)
                terms.append(f"{a:.5f} * k{j}")
            fc.driver.expression = f"{base:.6f}" + "".join(" + " + t for t in terms)
        info[o.name] = side
    return {k: [v[0], round(math.degrees(v[1]) * gain, 1), round(math.degrees(v[2]) * gain, 1)] for k, v in turns.items()} | {"objects": info}


def part_drivers(parts: list, key_id, names: set[str]) -> int:
    """The mouth parts' keys follow the head's keys of the same name (one control surface: the head)."""
    n = 0
    for o in parts:
        if not o.data.shape_keys:
            continue
        for kb in o.data.shape_keys.key_blocks[1:]:
            if kb.name not in names:
                continue
            fc = kb.driver_add("value")
            _key_var(fc, "k", key_id, kb.name)
            fc.driver.expression = "k"
            n += 1
    return n


def ease_keys(objs: list, key_id, boost: dict) -> list[str]:
    """A key's response eased out (5:4:15m): a driven key `<name>_ease` on each object with key `name` holds `b` times
    that key's motion and follows `(1 - (1 - k)^3) - k` of the head key's value k, so the key moves the face by
    (1 - b) k + b (1 - (1 - k)^3) of its motion: the same at 0 and 1, more at small values (0.2 shows 0.49 at b = 1),
    monotonic for b up to 1. Returns the keys added."""
    out = []
    for o in objs:
        sk = o.data.shape_keys
        if not sk:
            continue
        for name, b in boost.items():
            if name not in sk.key_blocks:
                continue
            n = len(o.data.vertices)
            a0, a1 = np.empty(n * 3), np.empty(n * 3)
            sk.key_blocks[0].data.foreach_get("co", a0)
            sk.key_blocks[name].data.foreach_get("co", a1)
            kb = o.shape_key_add(name=name + "_ease", from_mix=False)
            kb.data.foreach_set("co", a0 + float(b) * (a1 - a0))
            kb.slider_min, kb.value = -1.0, 0.0
            fc = kb.driver_add("value")
            _key_var(fc, "k", key_id, name)
            fc.driver.expression = "1 - (1 - k) * (1 - k) * (1 - k) - k"
            out.append(f"{o.name}:{kb.name}")
    return out


def tongue_poses(lco: np.ndarray, scale: np.ndarray, L: float) -> dict[str, np.ndarray]:
    """The speech driver's 16 tongue controls (5:4:15e) on the tongue blob, as world-space vertex motions at 1.
    `lco` are the blob's local coordinates (a unit sphere; -y its tip), `scale` its semi-axes (m), `L` the reference
    length; each moves the tip (t = frontness cubed) or the whole tongue (b = frontness) by a fraction of L about as
    far as the matching pose of NVIDIA's Audio2Face tongue moves its tip relative to its length."""
    u = lco
    f = np.clip((1 - u[:, 1]) / 2, 0, 1)  # 0 at the back, 1 at the tip
    t, b = f**3, f
    wx = u[:, 0] * scale[0]  # lateral offset (m)
    z = np.zeros(len(u))

    def d(dx=z, dy=z, dz=z):
        return np.stack([dx + z, dy + z, dz + z], 1)

    return {
        "tongueTipUp": d(dy=0.04 * L * t, dz=0.12 * L * t),
        "tongueTipDown": d(dy=0.03 * L * t, dz=-0.09 * L * t),
        "tongueTipLeft": d(dx=0.10 * L * t),
        "tongueTipRight": d(dx=-0.10 * L * t),
        "tongueRollUp": d(dz=0.12 * L * u[:, 0] ** 2 * (0.3 + 0.7 * b) + 0.08 * L * t),
        "tongueRollDown": d(dz=-0.10 * L * u[:, 0] ** 2 * (0.3 + 0.7 * b)),
        "tongueRollLeft": d(dz=-0.08 * L * u[:, 0] * b),
        "tongueRollRight": d(dz=0.08 * L * u[:, 0] * b),
        "tongueUp": d(dz=0.25 * L * (0.3 + 0.7 * b)),
        "tongueDown": d(dz=-0.06 * L * (0.5 + 0.5 * b)),
        "tongueLeft": d(dx=0.2 * L * b**2),
        "tongueRight": d(dx=-0.2 * L * b**2),
        "tongueIn": d(dy=0.15 * L * (0.3 + 0.7 * b)),
        "tongueStretch": d(dx=-0.15 * wx * b, dy=-0.35 * L * b),
        "tongueWide": d(dx=0.12 * wx),
        "tongueNarrow": d(dx=-0.12 * wx),
    }


def seal_close(Pc, dv_jaw, w_lips, seen, crease_poly, mxc, hwc, d_lips, edges, laplacian, smoothstep, seal, at=None,
               close_only=False) -> tuple[np.ndarray, dict]:
    """`mouthClose` built so `jawOpen + mouthClose` closes the lips over the open jaw (MPFB's mouthClose target, warped
    onto a mouth this wide, crumpled the lips into zigzags): under jawOpen, per x across the mouth, the gap between
    the visible upper lip's lowest point and the visible lower lip's highest (smoothed across x) is closed to 0.3 mm
    overlap, the upper lip moving seal[2] of it down and the lower lip the rest up, fading toward the corners (full
    to seal[0] mouth half-widths, none past seal[0] + 0.3) and into the skin over seal[1] m from the lips. Returns
    the mouthClose motion and the gaps before and after (mm). Upper and lower lip are told apart by the jaw's pull
    (the lower lip drops with it). `at` measures the gap at Pc + at instead (the lips still told apart by the jaw);
    `close_only` closes only open gaps (the rest's lips, 5:4:15n)."""
    S = Pc + (dv_jaw if at is None else at)
    lip = w_lips > 0.5
    vis = lip & seen  # read on the lips seen from the front at rest (the inner lips roll about)
    # the lower lip is what the jaw carries down (by the crease at rest, a smiling sculpt's lips cross it)
    drop = -dv_jaw[:, 2]
    up = drop < 0.25 * float(np.percentile(drop[vis], 95))
    xb = np.linspace(mxc - hwc, mxc + hwc, 25)

    def gaps(X):
        out = np.full(len(xb), np.nan)
        for i, xx in enumerate(xb):
            m = vis & (np.abs(Pc[:, 0] - xx) < 0.06 * hwc)
            if (m & up).sum() > 2 and (m & ~up).sum() > 2:
                out[i] = X[m & up, 2].min() - X[m & ~up, 2].max()
        return out

    gap = gaps(S)
    ok = ~np.isnan(gap)
    if not ok.any():
        return np.zeros_like(Pc), {"gap_mm": []}
    g = np.interp(xb, xb[ok], gap[ok])
    if close_only:
        g = np.maximum(g, 0.0)
    g = np.convolve(np.pad(g, 2, mode="edge"), np.ones(5) / 5, "valid") + 0.0003
    gx = np.interp(Pc[:, 0], xb, g)
    fx = 1 - smoothstep((np.abs(Pc[:, 0] - mxc) / hwc - seal[0]) / 0.3)
    fd = np.where(lip, 1.0, 1 - smoothstep(d_lips / seal[1]))
    share = seal[2] if len(seal) > 2 else 0.35
    corr = np.zeros_like(Pc)
    corr[:, 2] = np.where(up, -share, 1 - share) * gx * fx * fd
    corr = laplacian(corr, edges, (~lip).astype(float), 6)
    after = gaps(S + corr)

    def mm(a):
        return [round(1000 * float(v), 1) if not np.isnan(v) else None for v in a]

    return corr, {"gap_mm": mm(gap), "after_mm": mm(after)}


def fold_key(o, name: str) -> bool:
    """Fold shape key `name` into the rest: the basis (and the mesh) take its shape, every other key moves by the same
    offset, and the key is removed (so all keys at zero show what it showed)."""
    sk = o.data.shape_keys
    if not sk or name not in sk.key_blocks:
        return False
    kb = sk.key_blocks
    n = len(o.data.vertices)

    def get(b):
        a = np.empty(n * 3)
        b.data.foreach_get("co", a)
        return a

    off = get(kb[name]) - get(kb[0])
    for b in kb:
        if b.name != name:
            b.data.foreach_set("co", get(b) + off)
    o.data.vertices.foreach_set("co", get(kb[0]))
    o.shape_key_remove(kb[name])
    o.data.update()
    return True


def save_views(head, views: dict | None) -> dict:
    v = views if views is not None else VIEWS
    head["face_views"] = json.dumps(v)
    head["face_controls"] = json.dumps({"arkit": list(ARKIT_NAMES), "tongue": list(TONGUE_CONTROLS)})
    return v


def lid_side_drivers(skin_m, head, key_id, mid_x: float, P) -> None:
    """The closed-lid colour and lash line (5:4:7k) by side: each eye's from its own eyeBlink key (a point attribute
    `wrap_side`, 1 on the left, picks the side's amount)."""
    at = head.data.attributes.new("wrap_side", "FLOAT", "POINT")
    at.data.foreach_set("value", (P[:, 0] > mid_x).astype(np.float32))
    nt = skin_m.node_tree
    side = nt.nodes.new("ShaderNodeAttribute")
    side.attribute_name = "wrap_side"
    for nn in ("wrap_lid_amount", "wrap_lash_amount"):
        node = nt.nodes.get(nn)
        if node is None:
            continue
        vals = []
        for kname in ("eyeBlinkRight", "eyeBlinkLeft"):
            vn = nt.nodes.new("ShaderNodeValue")
            vn.name = f"{nn}_{kname}"
            fc = vn.outputs[0].driver_add("default_value")
            _key_var(fc, "k", key_id, kname)
            fc.driver.expression = "k"
            vals.append(vn)
        mx = nt.nodes.new("ShaderNodeMix")
        mx.data_type = "FLOAT"
        nt.links.new(side.outputs["Fac"], mx.inputs["Factor"])
        ins = {sk.identifier: sk for sk in mx.inputs}
        nt.links.new(vals[0].outputs[0], ins["A_Float"])
        nt.links.new(vals[1].outputs[0], ins["B_Float"])
        out = next(o for o in mx.outputs if o.identifier == "Result_Float")
        nt.links.new(out, node.inputs[1])


def tail_driver(skin_m, key_id, cover: float, rest_neutral: bool) -> None:
    """The smile's painted tails and creases (5:4:7k tail cover) on the ARKit rig: covered by `cover` at a neutral
    rest, uncovered as both mouthSmile keys come on, and covered by pucker and funnel (they draw the mouth in)."""
    node = skin_m.node_tree.nodes.get("wrap_tail_amount")
    if node is None:
        return
    fc = node.inputs[1].driver_add("default_value")
    for nm in ("mouthSmileLeft", "mouthSmileRight", "mouthPucker", "mouthFunnel"):
        _key_var(fc, nm, key_id, nm)
    base = f"{cover} * max(0, 1 - (mouthSmileLeft + mouthSmileRight) / 2)" if rest_neutral else "0"
    fc.driver.expression = f"min(1, {base} + mouthPucker + 0.5 * mouthFunnel)"
