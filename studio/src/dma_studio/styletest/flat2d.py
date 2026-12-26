"""Flat 2D cutout test: Ada and Bram cut from concept option 7 (`flat2d_s23.png`) into layers, with drawn eyes, brows,
nine mouth shapes and two-bone arms, animated over the café plate from `table_close` for the ten-second shot of 5:4:19
(Ada says her line while Bram listens and sips; Bram answers while Ada listens).

Everything is drawn at twice the output size and halved at the end, so the hard-edged layers come out antialiased.
Coordinates: "crop" pixels are the character's crop of the concept image; "screen" pixels are the 1280 x 720 frame.

Run: python -m dma_studio.styletest.flat2d CONCEPT_PNG PLATE_PNG SPEECH_DIR AUDIO_DIR OUT_DIR [--frames a:b] [--stills]
"""

from __future__ import annotations

import json
import math
import subprocess
import sys
from dataclasses import dataclass, field
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw

FPS = 30
DURATION = 10.0
W, H = 1280, 720
SS = 2  # supersampling of the working canvas
SCALE = 1.1  # screen px per crop px
U = SCALE * SS  # layer px per crop px
INK = (38, 34, 36)


# ---------------------------------------------------------------- character definitions (crop coordinates)

@dataclass
class Char:
    name: str
    crop_x: int  # left of the crop in the concept image
    crop_w: int
    screen_x0: float  # screen x of crop x = 0
    screen_y0: float  # screen y of crop y = 0
    toward: int  # +1 if the partner is to the right
    head_poly: list
    neck: tuple  # head pivot
    hip: tuple  # torso pivot
    erase: list  # [("ellipse"|"rect", box, colour_point or None)]
    keep_colour: tuple  # pixels near this colour are never erased (hair, beard)
    arm_cut: dict  # side -> ((x_at_y0, y0), (x_at_y1, y1)) the inner line of the sleeve
    arm_top: float
    shoulders: dict  # side -> crop point
    sleeve_r: float
    upper: float
    fore: float
    hand_r: float
    sleeve_pt: tuple
    cuff_pt: tuple
    skin_pt: tuple
    hole_pt: tuple  # colour under the chin in the torso layer
    eyes: tuple
    eye_r: tuple  # sclera rx, ry
    iris_r: float
    brows: tuple
    brow_len: float
    brow_w: float
    brow_col: tuple
    nose: list
    mouth: tuple
    mouth_w: float
    mouth_fill_pt: tuple | None = None  # beard colour sampled here fills the old mouth
    mouth_fill_box: tuple | None = None
    freckles: list = field(default_factory=list)
    lashes: bool = False


ADA = Char(
    name="ada", crop_x=229, crop_w=330, screen_x0=118.5, screen_y0=145.8, toward=+1,
    head_poly=[(40, 0), (300, 0), (300, 222), (216, 226), (204, 237), (190, 244), (172, 247), (155, 244), (140, 237),
               (128, 226), (40, 222)],
    neck=(172, 240), hip=(168, 470),
    erase=[("ellipse", (128, 156, 216, 228)), ("rect", (131, 150, 211, 166)), ("ellipse", (128, 162, 216, 214))],
    keep_colour=(140, 76, 58),
    arm_cut={"far": ((98, 300), (82, 525)), "near": ((247, 300), (262, 525))},
    arm_top=300,
    shoulders={"far": (86, 318), "near": (259, 318)},
    sleeve_r=14.5, upper=108, fore=92, hand_r=15,
    sleeve_pt=(78, 430), cuff_pt=(70, 516), skin_pt=(172, 168), hole_pt=(120, 262),
    eyes=((143, 176), (200, 176)), eye_r=(12.5, 10.5), iris_r=9.0,
    brows=((142, 157), (198, 157)), brow_len=17, brow_w=2.6, brow_col=(92, 46, 34),
    nose=[(172, 186), (170, 196), (175, 199)],
    mouth=(172, 218), mouth_w=28,
    freckles=[(139, 194), (146, 201), (152, 191), (194, 191), (201, 201), (208, 194)],
    lashes=True,
)

BRAM = Char(
    name="bram", crop_x=558, crop_w=366, screen_x0=787.0, screen_y0=145.8, toward=-1,
    head_poly=[(20, 0), (345, 0), (345, 190), (232, 192), (222, 197), (210, 202), (195, 207), (175, 210), (155, 207),
               (140, 202), (128, 197), (118, 192), (20, 190)],
    neck=(175, 205), hip=(178, 470),
    erase=[("ellipse", (134, 102, 220, 166)), ("rect", (131, 106, 214, 122))],
    keep_colour=(112, 92, 76),
    arm_cut={"far": ((76, 270), (76, 525)), "near": ((276, 270), (278, 525))},
    arm_top=270,
    shoulders={"far": (52, 292), "near": (302, 292)},
    sleeve_r=23, upper=118, fore=100, hand_r=17,
    sleeve_pt=(45, 430), cuff_pt=(40, 512), skin_pt=(175, 92), hole_pt=(175, 240),
    eyes=((151, 131), (204, 131)), eye_r=(12, 8.5), iris_r=8.0,
    brows=((143, 114), (197, 114)), brow_len=21, brow_w=6.0, brow_col=(30, 26, 24),
    nose=[(173, 128), (170, 152), (172, 158), (180, 159)],
    mouth=(175, 179), mouth_w=30,
    mouth_fill_pt=(158, 168), mouth_fill_box=(147, 169, 203, 190),
)
# Ada's "far" arm is her right (screen left); Bram's "far" arm is his left (screen right). "near" is the table side.
for c in (ADA, BRAM):
    if c.toward < 0:  # Bram's table side is screen-left: swap so "near" is the arm toward the table
        c.arm_cut = {"near": c.arm_cut["far"], "far": c.arm_cut["near"]}
        c.shoulders = {"near": c.shoulders["far"], "far": c.shoulders["near"]}


# ---------------------------------------------------------------- layers

def _px(img: Image.Image, p) -> tuple:
    a = np.asarray(img.convert("RGB")).astype(int)
    x, y = int(p[0]), int(p[1])
    return tuple(int(v) for v in np.median(a[y - 1:y + 2, x - 1:x + 2].reshape(-1, 3), axis=0))


@dataclass
class Rig:
    c: Char
    head: Image.Image
    torso: Image.Image
    colours: dict


def build_rig(concept: Path, c: Char) -> Rig:
    src = Image.open(concept).convert("RGB")
    crop = src.crop((c.crop_x, 0, c.crop_x + c.crop_w, 540))
    a = np.asarray(crop).astype(int)
    bg = a[4, 4]
    # alpha: flood the background from the crop's border
    diff = np.abs(a - bg).sum(2)
    from scipy import ndimage
    bgmask = diff < 40
    lab, _ = ndimage.label(bgmask)
    border = set(np.unique(np.concatenate([lab[0], lab[:, 0], lab[:, -1]]))) - {0}
    outside = np.isin(lab, list(border))
    # one pixel in from the flood, so no light background fringe survives around the dark outline
    alpha = ndimage.binary_erosion(~outside, iterations=1).astype(np.uint8) * 255
    col = {
        "skin": _px(crop, c.skin_pt), "sleeve": _px(crop, c.sleeve_pt), "cuff": _px(crop, c.cuff_pt),
        "hole": _px(crop, c.hole_pt), "freckle": (204, 132, 108),
    }
    rgb = a.copy()
    # erase the drawn features with skin, sparing hair and beard
    yy, xx = np.mgrid[0:a.shape[0], 0:a.shape[1]]
    er = np.zeros(a.shape[:2], bool)
    for kind, (x0, y0, x1, y1) in c.erase:
        if kind == "rect":
            er |= (xx >= x0) & (xx <= x1) & (yy >= y0) & (yy <= y1)
        else:
            cx, cy, rx, ry = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
            er |= ((xx - cx) / rx) ** 2 + ((yy - cy) / ry) ** 2 <= 1
    keep = np.abs(a - np.array(c.keep_colour)).sum(2) < 70
    rgb[er & ~keep] = col["skin"]
    if c.mouth_fill_box:
        col["beard"] = _px(crop, c.mouth_fill_pt)
        x0, y0, x1, y1 = c.mouth_fill_box
        cx, cy, rx, ry = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) / 2, (y1 - y0) / 2
        rgb[((xx - cx) / rx) ** 2 + ((yy - cy) / ry) ** 2 <= 1] = col["beard"]
    # masks: head polygon; arms (outside the sleeve's inner line, below the shoulder line)
    hm = Image.new("L", (a.shape[1], a.shape[0]), 0)
    ImageDraw.Draw(hm).polygon(c.head_poly, fill=255)
    head_m = np.asarray(hm) > 0
    arm_m = np.zeros_like(head_m)
    for side, ((xa, ya), (xb, yb)) in c.arm_cut.items():
        line_x = xa + (xb - xa) * (yy - ya) / (yb - ya)
        left = c.shoulders[side][0] < line_x.mean()
        arm_m |= (yy >= c.arm_top) & ((xx < line_x - 1.5) if left else (xx > line_x + 1.5))
    rgba = np.dstack([rgb, alpha]).astype(np.uint8)
    head = rgba.copy()
    head[~head_m, 3] = 0
    torso = rgba.copy()
    torso[arm_m, 3] = 0
    hole = head_m & (alpha > 0) & (yy > min(p[1] for p in c.head_poly[2:]) - 4)
    torso[hole, :3] = col["hole"]
    torso[head_m & ~hole, 3] = 0

    def up(arr: np.ndarray) -> Image.Image:
        im = Image.fromarray(arr, "RGBA")
        big = im.resize((round(im.width * U), round(im.height * U)), Image.LANCZOS)
        # snap colours to the concept's own flat palette, so the upscaled edges stay hard
        rgbq = big.convert("RGB").quantize(colors=40, method=Image.Quantize.MEDIANCUT, dither=Image.Dither.NONE).convert("RGB")
        al = big.getchannel("A").point(lambda v: 255 if v > 110 else 0)
        rgbq.putalpha(al)
        return rgbq

    return Rig(c, up(head), up(torso), col)


# ---------------------------------------------------------------- animation curves

def ease(u: float) -> float:
    u = min(max(u, 0.0), 1.0)
    return u * u * (3 - 2 * u)


def track(keys: list, t: float):
    """Eased interpolation through (time, value) keys; values are numbers or tuples."""
    if t <= keys[0][0]:
        return keys[0][1]
    for (t0, v0), (t1, v1) in zip(keys, keys[1:]):
        if t <= t1:
            u = ease((t - t0) / (t1 - t0)) if t1 > t0 else 1.0
            if isinstance(v0, tuple):
                return tuple(a + (b - a) * u for a, b in zip(v0, v1))
            return v0 + (v1 - v0) * u
    return keys[-1][1]


def blink_amount(t: float, times: list[float]) -> float:
    """0 open .. 1 closed: 2 frames down, 2 closed, 3 up."""
    for b in times:
        f = (t - b) * FPS
        if 0 <= f < 2:
            return 0.5 + 0.5 * f / 2
        if 2 <= f < 4:
            return 1.0
        if 4 <= f < 7:
            return 1.0 - (f - 4) / 3
    return 0.0


# ---------------------------------------------------------------- visemes from the speech curves

SHAPES = "XABCDEFGH"


def visemes(curves: dict, bilabials: list[float], start: float) -> list[tuple[float, str]]:
    """One mouth shape per curve frame (30 fps), from the Audio2Face weights; the measured M, B and P force A."""
    out = []
    W_ = curves["weights"]
    for i, w in enumerate(W_):
        t = i / curves["fps"]
        jaw = w.get("jawOpen", 0) - 0.5 * w.get("mouthClose", 0)
        rnd = w.get("mouthFunnel", 0) + w.get("mouthPucker", 0)
        roll = w.get("mouthRollLower", 0)
        if any(abs(t - b) <= 0.034 for b in bilabials):
            s = "A"
        elif jaw < 0.03 and rnd < 0.2:
            s = "X"
        elif roll > 0.12 and jaw < 0.12:
            s = "G"
        elif rnd > 0.38:
            s = "E" if jaw > 0.13 else "F"
        elif jaw > 0.22:
            s = "D"
        elif jaw > 0.12:
            s = "C" if w.get("mouthUpperUpLeft", 0) < 0.25 else "H"
        else:
            s = "B"
        out.append((start + t, s))
    # hold every shape at least two frames (no single-frame flicker), but never drop an A
    for i in range(1, len(out) - 1):
        if out[i][1] != out[i - 1][1] and out[i][1] != out[i + 1][1] and out[i][1] != "A":
            out[i] = (out[i][0], out[i - 1][1])
    return out


def brow_curve(curves: dict, start: float) -> list[tuple[float, float]]:
    v = np.array([(w.get("browInnerUp", 0) + w.get("browOuterUpLeft", 0)) / 2 - w.get("browDownLeft", 0) for w in curves["weights"]])
    v = (v - np.median(v)) / max(np.ptp(v), 1e-3)
    return [(start + i / curves["fps"], float(x)) for i, x in enumerate(v)]


def sample(seq: list[tuple[float, object]], t: float, default):
    if not seq or t < seq[0][0] or t > seq[-1][0] + 1 / FPS:
        return default
    i = min(int(round((t - seq[0][0]) * FPS)), len(seq) - 1)
    return seq[i][1]


# ---------------------------------------------------------------- drawing

def rot(p, c, deg):
    """Rotate point p about c by deg, counter-clockwise on screen (y down)."""
    th = math.radians(deg)
    dx, dy = p[0] - c[0], p[1] - c[1]
    return (c[0] + dx * math.cos(th) + dy * math.sin(th), c[1] - dx * math.sin(th) + dy * math.cos(th))


def ellipse_pts(cx, cy, rx, ry, deg=0.0, n=40, a0=0.0, a1=2 * math.pi):
    pts = []
    for k in range(n + 1):
        a = a0 + (a1 - a0) * k / n
        pts.append(rot((cx + rx * math.cos(a), cy + ry * math.sin(a)), (cx, cy), deg))
    return pts


def draw_eye(d: ImageDraw.ImageDraw, cx, cy, rx, ry, ir, look, closed, skin, lashes, side):
    """An option-7 eye: white with a big black iris and a highlight; `closed` 0..1 brings the lid down."""
    if closed > 0.85:
        pts = ellipse_pts(cx, cy - ry * 0.1, rx * 1.05, ry * 0.55, a0=0.15, a1=math.pi - 0.15, n=16)
        d.line(pts, fill=INK, width=max(3, int(U * 1.6)), joint="curve")
        if lashes:
            ox = cx + side * rx * 1.0
            d.line([(ox, cy), (ox + side * U * 4, cy - U * 1.5)], fill=INK, width=int(U * 1.4))
        return
    d.ellipse([cx - rx, cy - ry, cx + rx, cy + ry], fill=(250, 248, 244), outline=INK, width=int(U * 1.3))
    ix, iy = cx + look[0], cy + look[1]
    d.ellipse([ix - ir, iy - ir, ix + ir, iy + ir], fill=INK)
    hr = ir * 0.34
    d.ellipse([ix + ir * 0.25 - hr, iy - ir * 0.4 - hr, ix + ir * 0.25 + hr, iy - ir * 0.4 + hr], fill=(255, 255, 255))
    if closed > 0.05:
        lid_y = cy - ry + 2 * ry * closed
        d.rectangle([cx - rx - U * 2, cy - ry - U * 3, cx + rx + U * 2, lid_y], fill=skin)
        d.line(ellipse_pts(cx, lid_y, rx * 1.02, ry * 0.18, a0=0.0, a1=math.pi, n=12), fill=INK, width=int(U * 1.6))
    else:
        d.arc([cx - rx, cy - ry, cx + rx, cy + ry], 200, 340, fill=INK, width=int(U * 2.0))
    if lashes:
        ox, oy = cx + side * rx * 0.92, cy - ry * 0.45
        d.line([(ox, oy), (ox + side * U * 4.5, oy - U * 2.5)], fill=INK, width=int(U * 1.6))


def draw_brow(d, cx, cy, length, width, col, raise_, tilt_deg, side):
    pts = []
    for k in range(9):
        s = -1 + 2 * k / 8
        pts.append((cx + s * length / 2, cy - raise_ - (1 - s * s) * width * 0.6))
    inner = (cx - side * length / 2, cy)
    pts = [rot(p, (cx, cy - raise_), side * tilt_deg) for p in pts]
    d.line(pts, fill=col, width=int(width), joint="curve")
    for p in (pts[0], pts[-1]):
        r = width / 2
        d.ellipse([p[0] - r, p[1] - r, p[0] + r, p[1] + r], fill=col)


MOUTH_DARK = (92, 36, 40)
TONGUE = (222, 110, 112)
TEETH = (252, 250, 246)


def draw_mouth(d, cx, cy, w, shape, smile=1.0):
    """Nine mouth shapes in the option-7 line style (Rhubarb's A-H and X)."""
    hw = w / 2
    lw = max(3, int(U * 1.5))
    if shape in "XA":
        k = 0.22 * smile if shape == "X" else 0.04
        span = 1.0 if shape == "X" else 0.75
        pts = [(cx + s * hw * span, cy - k * w * (1 - s * s) * -1 - 0.0) for s in np.linspace(-1, 1, 13)]
        pts = [(x, cy + (k * w) * (1 - ((x - cx) / (hw * span)) ** 2) - k * w * 0.5) for x, _ in pts]
        d.line(pts, fill=INK, width=lw + (1 if shape == "A" else 0), joint="curve")
        return
    # (width scale, opening height in mouth widths, teeth top band, tongue)
    spec = {"B": (0.9, 0.20, 0.55, 0.0), "C": (0.95, 0.36, 0.28, 0.25), "D": (1.0, 0.56, 0.18, 0.30),
            "E": (0.62, 0.48, 0.12, 0.25), "F": (0.38, 0.32, 0.0, 0.0), "G": (0.85, 0.16, 0.75, 0.0),
            "H": (0.9, 0.36, 0.22, 0.45)}[shape]
    sw, sh, teeth, tongue = spec
    rx, h = hw * sw, w * sh
    top = []
    bot = []
    for s in np.linspace(-1, 1, 21):
        x = cx + s * rx
        if shape in "EF":  # round: an ellipse
            yt = cy - h / 2 * math.sqrt(max(0, 1 - s * s))
            yb = cy + h / 2 * math.sqrt(max(0, 1 - s * s))
        else:  # D-shape: a flat-ish smiling top and a round bottom
            yt = cy - h * 0.12 * (1 - s * s) - 0.10 * h * s * s * smile
            yb = cy + h * 0.88 * math.sqrt(max(0, 1 - s * s)) - 0.10 * h * s * s * smile
        top.append((x, yt))
        bot.append((x, yb))
    poly = top + bot[::-1]
    d.polygon(poly, fill=MOUTH_DARK)
    ymin = min(p[1] for p in top)
    ymax = max(p[1] for p in bot)
    if tongue:
        tl = [(x, max(y, ymax - (ymax - ymin) * tongue)) for x, y in bot]
        tl = [(x, min(y, yb)) for (x, y), (_, yb) in zip(tl, bot)]
        if shape == "H":
            tl = [(x, max(yt, min(yb, cy + (yb - cy) * 0.1 - abs(x - cx) * 0.2))) for (x, yt), (_, yb) in zip(top, bot)]
            d.polygon([(x, y) for x, y in tl] + bot[::-1], fill=TONGUE)
        else:
            d.polygon(tl + bot[::-1], fill=TONGUE)
    if teeth:
        ty = ymin + (ymax - ymin) * teeth
        tt = [(x, min(max(y, ymin), ty)) for x, y in top]
        bb = [(x, min(yb, ty)) for (x, _), (_, yb) in zip(top, bot)]
        d.polygon(tt + bb[::-1], fill=TEETH)
    d.polygon(poly, outline=INK, width=lw)


def ik(s, target, l1, l2, bend):
    """Two-bone IK in the plane: returns elbow and wrist; `bend` +1/-1 picks the elbow side."""
    dx, dy = target[0] - s[0], target[1] - s[1]
    dist = max(1e-3, math.hypot(dx, dy))
    # a hand close to the shoulder is a reach toward the camera: shorten both bones (flat foreshortening) instead of
    # folding the arm into a zig-zag
    k = min(1.0, max(0.5, dist / (0.82 * (l1 + l2))))
    l1, l2 = l1 * k, l2 * k
    reach = min(dist, l1 + l2 - 1e-3)
    a = math.atan2(dy, dx)
    cos_e = (l1 * l1 + reach * reach - l2 * l2) / (2 * l1 * reach)
    e_ang = a + bend * math.acos(max(-1, min(1, cos_e)))
    e = (s[0] + l1 * math.cos(e_ang), s[1] + l1 * math.sin(e_ang))
    w_ang = math.atan2(s[1] + reach * math.sin(a) - e[1], s[0] + reach * math.cos(a) - e[0])
    w = (e[0] + l2 * math.cos(w_ang), e[1] + l2 * math.sin(w_ang))
    return e, w


def draw_arm(d, s, e, w, r, col_sleeve, col_cuff, col_skin, hand_r, hand_dir_deg, ink_w, side):
    for (p, q) in ((s, e), (e, w)):
        d.line([p, q], fill=INK, width=int(2 * r + 2 * ink_w))
    for p in (s, e):
        d.ellipse([p[0] - r - ink_w, p[1] - r - ink_w, p[0] + r + ink_w, p[1] + r + ink_w], fill=INK)
    for (p, q) in ((s, e), (e, w)):
        d.line([p, q], fill=col_sleeve, width=int(2 * r))
    for p in (s, e):
        d.ellipse([p[0] - r, p[1] - r, p[0] + r, p[1] + r], fill=col_sleeve)
    # the hand first (it sits under the fleece cuff)
    th = math.radians(hand_dir_deg)
    hc = (w[0] + math.cos(th) * hand_r * 0.9, w[1] + math.sin(th) * hand_r * 0.9)
    deg = -hand_dir_deg  # ellipse_pts rotates counter-clockwise on screen
    pal = ellipse_pts(hc[0], hc[1], hand_r * 1.05, hand_r * 0.82, deg=deg, n=28)
    thumb_c = rot((hc[0] + hand_r * 0.1, hc[1] - side * hand_r * 0.75), hc, deg)
    thumb = ellipse_pts(thumb_c[0], thumb_c[1], hand_r * 0.5, hand_r * 0.3, deg=deg + side * 35, n=16)
    d.polygon(thumb, fill=col_skin, outline=INK, width=int(ink_w))
    d.polygon(pal, fill=col_skin, outline=INK, width=int(ink_w))
    # cuff: a short fat band just above the wrist
    ux, uy = (w[0] - e[0]), (w[1] - e[1])
    n = math.hypot(ux, uy) or 1
    ux, uy = ux / n, uy / n
    c0 = (w[0] - ux * r * 0.9, w[1] - uy * r * 0.9)
    c1 = (w[0] - ux * r * 0.05, w[1] - uy * r * 0.05)
    d.line([c0, c1], fill=INK, width=int(2 * r * 1.12 + 2 * ink_w))
    d.line([c0, c1], fill=col_cuff, width=int(2 * r * 1.12))


def mug_sprite(body, size, handle_side: int) -> tuple[Image.Image, tuple, tuple]:
    """A flat mug: returns the sprite, its base-centre and its handle point (sprite pixels)."""
    mw, mh = size
    pad = int(mw * 0.6)
    im = Image.new("RGBA", (mw + 2 * pad, mh + 2 * pad), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    x0, y0 = pad, pad
    iw = max(3, int(U * 1.6))
    hx = x0 + (mw if handle_side > 0 else 0)
    d.ellipse([hx - mw * 0.32, y0 + mh * 0.22, hx + mw * 0.32, y0 + mh * 0.72], outline=INK, width=int(mw * 0.16) + iw)
    d.ellipse([hx - mw * 0.32 + iw / 2, y0 + mh * 0.22 + iw / 2, hx + mw * 0.32 - iw / 2, y0 + mh * 0.72 - iw / 2], outline=body,
              width=int(mw * 0.16) - iw // 2)
    d.rounded_rectangle([x0, y0, x0 + mw, y0 + mh], radius=mw * 0.16, fill=body, outline=INK, width=iw)
    d.ellipse([x0, y0 - mh * 0.08, x0 + mw, y0 + mh * 0.14], fill=(236, 226, 214), outline=INK, width=iw)
    d.ellipse([x0 + mw * 0.1, y0 - mh * 0.02, x0 + mw * 0.9, y0 + mh * 0.10], fill=(96, 58, 40))
    return im, (x0 + mw / 2, y0 + mh), (hx + handle_side * mw * 0.2, y0 + mh * 0.47)


def paste_rot(canvas: Image.Image, layer: Image.Image, pivot_layer, pivot_world, deg):
    """Rotate `layer` by deg (ccw on screen) about its own `pivot_layer` and paste so that pivot lands on `pivot_world`."""
    r = layer.rotate(deg, resample=Image.BICUBIC, center=pivot_layer, expand=False) if abs(deg) > 1e-3 else layer
    x = round(pivot_world[0] - pivot_layer[0])
    y = round(pivot_world[1] - pivot_layer[1])
    canvas.alpha_composite(r, (x, y)) if x >= 0 and y >= 0 else canvas.paste(r, (x, y), r)


# ---------------------------------------------------------------- the performance

@dataclass
class Perf:
    lean: list
    tilt: list
    bob_phase: float
    look: list  # (dx, dy) crop px
    blinks: list
    brow_extra: list
    near_hand: list  # screen targets; "MUG" to hold the mug
    far_hand: list
    mug: list  # (x_base, y_base, deg) screen; mug position when not held follows this
    smile: list
    speech: list = field(default_factory=list)
    brows: list = field(default_factory=list)


def performances(speech: Path) -> dict[str, Perf]:
    ada_c = json.loads((speech / "ada_line3_joy06_amazement03.json").read_text())
    bram_c = json.loads((speech / "bram_line1_joy05.json").read_text())
    A0, B0 = 0.6, 6.3  # line starts in the shot
    ada_bil = [0.06, 0.51, 1.27, 1.59, 1.71, 3.00, 3.43, 3.60, 3.83, 4.16]
    bram_bil = [0.02, 1.17, 1.30, 1.56, 1.94, 2.40]
    ada_mug = (492.0, 552.0)
    bram_mug = (788.0, 552.0)
    ada = Perf(
        lean=[(0, -1.5), (A0 + 0.3, -2.5), (A0 + 2.4, -1.0), (A0 + 3.0, -3.0), (A0 + 5.0, -2.0), (B0, -3.0), (10, -3.5)],
        tilt=[(0, -2.0), (A0 + 0.2, -1.0), (A0 + 0.9, 2.0), (A0 + 1.7, -1.5), (A0 + 2.3, 1.0), (A0 + 2.9, -2.0),
              (A0 + 3.4, 3.0), (A0 + 4.1, 0.5), (A0 + 4.6, -2.5), (A0 + 5.2, 1.5), (B0 - 0.3, -3.0), (B0 + 0.9, -4.5),
              (B0 + 1.4, -2.5), (B0 + 2.2, -5.0), (B0 + 2.7, -3.0), (B0 + 3.2, -4.0), (10, -4.0)],
        bob_phase=0.0,
        look=[(0, (3.0, 0.0)), (A0 + 2.9, (3.0, 0.0)), (A0 + 3.05, (2.0, -3.2)), (A0 + 3.75, (2.0, -3.2)),
              (A0 + 3.9, (3.0, 0.0)), (10, (3.5, 0.5))],
        blinks=[0.25, A0 + 2.5, A0 + 5.3, B0 + 0.8, B0 + 3.2],
        brow_extra=[(0, 0.0), (A0 + 3.0, 0.0), (A0 + 3.3, 2.0), (A0 + 4.0, 0.5), (B0 + 0.6, 0.0), (B0 + 1.0, 1.5),
                    (B0 + 1.6, 0.3), (10, 0.3)],
        near_hand=[(0, (478.0, 553.0)), (A0 + 0.4, (478.0, 553.0)), (B0 - 0.6, (478.0, 553.0)), (B0 - 0.2, "MUG"),
                   (10, "MUG")],
        far_hand=[(0, (252.0, 702.0)), (A0 + 1.2, (252.0, 702.0)), (A0 + 1.6, (238.0, 560.0)), (A0 + 2.4, (246.0, 566.0)),
                  (A0 + 2.8, (222.0, 560.0)), (A0 + 3.1, (178.0, 468.0)), (A0 + 3.8, (182.0, 474.0)),
                  (A0 + 4.3, (262.0, 600.0)), (A0 + 4.6, (300.0, 575.0)), (A0 + 5.0, (302.0, 572.0)),
                  (A0 + 5.6, (252.0, 702.0)), (10, (252.0, 702.0))],
        mug=[(0, ada_mug + (0.0,)), (10, ada_mug + (0.0,))],
        smile=[(0, 1.0), (10, 1.0)],
    )
    sip_mouth = (972.0, 343.0)
    bram = Perf(
        lean=[(0, 2.0), (A0 + 1.0, 2.5), (A0 + 2.0, 1.0), (A0 + 3.3, 2.5), (B0, 2.0), (B0 + 0.5, 3.0), (B0 + 1.8, 1.5),
              (B0 + 2.6, 3.0), (10, 2.5)],
        tilt=[(0, 3.0), (A0 + 0.6, 4.0), (1.9, 3.5), (2.3, 1.0), (A0 + 2.1, -2.0), (3.2, -2.5), (3.7, 2.0), (A0 + 4.0, 3.5),
              (5.2, 6.0), (5.45, 2.5), (5.75, 5.0), (B0 - 0.2, 2.0), (B0 + 0.4, -1.0), (B0 + 1.0, 2.5), (B0 + 1.6, -1.5),
              (B0 + 2.2, 1.0), (B0 + 2.8, 3.0), (10, 2.0)],
        bob_phase=1.7,
        look=[(0, (-3.0, 0.0)), (2.2, (-3.0, 0.0)), (2.4, (-1.0, 1.5)), (3.5, (-1.0, 1.5)), (3.7, (-3.0, 0.0)),
              (B0 + 1.45, (-3.0, 0.0)), (B0 + 1.6, (2.0, -3.0)), (B0 + 2.2, (2.0, -3.0)), (B0 + 2.35, (-3.0, 0.0)),
              (10, (-3.0, 0.0))],
        blinks=[1.05, 2.45, 4.6, B0 + 1.1, B0 + 3.15],
        brow_extra=[(0, 0.0), (A0 + 3.0, 0.0), (A0 + 3.3, 1.5), (A0 + 4.0, 0.0), (B0 + 0.8, 0.0), (B0 + 1.1, 2.5),
                    (B0 + 1.8, 0.5), (10, 0.0)],
        near_hand=[(0, (812.0, 548.0)), (1.5, (812.0, 548.0)), (1.95, "MUG"), (4.25, "MUG"), (4.7, (812.0, 548.0)),
                   (10, (812.0, 548.0))],
        far_hand=[(0, (1104.0, 702.0)), (B0 + 0.6, (1104.0, 702.0)), (B0 + 1.0, (1004.0, 548.0)), (B0 + 1.6, (1006.0, 552.0)),
                  (B0 + 2.0, (1104.0, 702.0)), (B0 + 2.2, (1100.0, 560.0)), (B0 + 2.8, (1110.0, 556.0)),
                  (B0 + 3.3, (1104.0, 702.0)), (10, (1104.0, 702.0))],
        mug=[(0, bram_mug + (0.0,)), (2.05, bram_mug + (0.0,)), (2.65, (sip_mouth[0], sip_mouth[1] + 30, 28.0)),
             (3.55, (sip_mouth[0] - 2, sip_mouth[1] + 28, 34.0)), (4.15, bram_mug + (0.0,)), (10, bram_mug + (0.0,))],
        smile=[(0, 1.0), (10, 1.0)],
    )
    ada.speech = visemes(ada_c, ada_bil, A0)
    bram.speech = visemes(bram_c, bram_bil, B0)
    ada.brows = brow_curve(ada_c, A0)
    bram.brows = brow_curve(bram_c, B0)
    # Bram's mouth behind the mug while he sips: a small round "oo"
    bram.speech_override = [(2.55, 3.65, "F")]
    ada.speech_override = []
    # the sip tilts his head back a touch
    bram.tilt = [(t, v) for t, v in bram.tilt]
    return {"ada": ada, "bram": bram}


def frame(t: float, plate: Image.Image, rigs: dict[str, Rig], perfs: dict[str, Perf], mugs: dict) -> Image.Image:
    cv = plate.copy()
    d = ImageDraw.Draw(cv)
    for name in ("ada", "bram"):
        rig, p, c = rigs[name], perfs[name], rigs[name].c
        ox, oy = c.screen_x0 * SS, c.screen_y0 * SS
        L = lambda q: (q[0] * U, q[1] * U)  # crop -> layer px
        Wd = lambda q: (ox + q[0] * U, oy + q[1] * U)  # crop -> world (canvas) px at rest
        lean = track(p.lean, t)
        bob = math.sin(2 * math.pi * 0.23 * t + p.bob_phase) * 0.8 * U
        hip_w = Wd(c.hip)
        hip_w = (hip_w[0], hip_w[1] + bob * 0.3)
        T = lambda q: rot((Wd(q)[0], Wd(q)[1] + bob), hip_w, lean)  # crop point -> world through the torso
        # head layer with today's face drawn in
        head = rig.head.copy()
        hd = ImageDraw.Draw(head)
        look = track(p.look, t)
        blink = blink_amount(t, p.blinks)
        turn = 4.0 * c.toward
        braw = sample(p.brows, t, 0.0)
        brow_up = (braw * 2.2 + track(p.brow_extra, t)) * U
        for k, ((ex, ey), (bx, by)) in enumerate(zip(c.eyes, c.brows)):
            side = -1 if k == 0 else 1
            draw_eye(hd, (ex + turn) * U, ey * U, c.eye_r[0] * U, c.eye_r[1] * U, c.iris_r * U,
                     (look[0] * U, look[1] * U), blink, rig.colours["skin"], c.lashes, side)
            draw_brow(hd, (bx + turn) * U, by * U, c.brow_len * U, c.brow_w * U, c.brow_col, brow_up + blink * -1.5 * U,
                      4.0 * min(1, max(0, brow_up / (2 * U))), side)
        for fx, fy in c.freckles:
            r = 1.3 * U
            hd.ellipse([(fx + turn) * U - r, fy * U - r, (fx + turn) * U + r, fy * U + r], fill=rig.colours["freckle"])
        hd.line([((x + turn * 1.3) * U, y * U) for x, y in c.nose], fill=INK, width=int(U * 1.7), joint="curve")
        shape = sample(p.speech, t, "X")
        for t0, t1, s in getattr(p, "speech_override", []):
            if t0 <= t <= t1:
                shape = s
        draw_mouth(hd, (c.mouth[0] + turn) * U, c.mouth[1] * U, c.mouth_w * U, shape, track(p.smile, t))
        tilt = track(p.tilt, t)
        # torso, then the head over it (the chin sits over the scarf or collar, as in the concept)
        paste_rot(cv, rig.torso, L(c.hip), hip_w, lean)
        paste_rot(cv, head, L(c.neck), T(c.neck), lean + tilt)
        # mug and arms
        mug_im, mug_base, mug_handle = mugs[name]
        held = track_hand(p.near_hand, t)
        mx, my, mdeg = track(p.mug, t)
        mug_w = (mx * SS, my * SS)
        handle_w = rot((mug_w[0] + mug_handle[0] - mug_base[0], mug_w[1] + mug_handle[1] - mug_base[1]), mug_w, mdeg)
        if held[1] < 0.5:
            paste_rot(cv, mug_im, mug_base, mug_w, mdeg)
        for side in ("far", "near"):
            sh = T(c.shoulders[side])
            if side == "near":
                tgt, grip = held
                hand_t = (handle_w[0], handle_w[1]) if grip >= 1 else (
                    tgt[0] * SS + (handle_w[0] - tgt[0] * SS) * grip, tgt[1] * SS + (handle_w[1] - tgt[1] * SS) * grip)
            else:
                ft = track(p.far_hand, t)
                hand_t = (ft[0] * SS, ft[1] * SS)
            out = -1 if sh[0] < hip_w[0] else 1  # elbows bend outward
            bend = out  # the elbow hangs down and out
            r = c.sleeve_r * U
            # aim the wrist so the hand's centre lands on the target
            e, w = ik(sh, hand_t, c.upper * U, c.fore * U, bend)
            hand_dir = math.degrees(math.atan2(w[1] - e[1], w[0] - e[0]))
            back = c.hand_r * U * 0.9
            e, w = ik(sh, (hand_t[0] - math.cos(math.radians(hand_dir)) * back, hand_t[1] - math.sin(math.radians(hand_dir)) * back),
                      c.upper * U, c.fore * U, bend)
            hand_dir = math.degrees(math.atan2(w[1] - e[1], w[0] - e[0]))
            draw_arm(d, sh, e, w, r, rig.colours["sleeve"], rig.colours["cuff"], rig.colours["skin"], c.hand_r * U, hand_dir,
                     U * 1.4, out)
        if held[1] >= 0.5:  # held: the fingers go behind the mug
            paste_rot(cv, mug_im, mug_base, mug_w, mdeg)
    return cv.resize((W, H), Image.LANCZOS).convert("RGB")


def track_hand(keys, t):
    """Near-hand keys mix screen targets with "MUG": returns (last free target, grip 0..1)."""
    free = [(k, v) for k, v in keys if v != "MUG"]
    grip_keys = [(k, 1.0 if v == "MUG" else 0.0) for k, v in keys]
    # the free target to blend from is the nearest free key before t (or after, if none)
    before = [v for k, v in free if k <= t]
    tgt = before[-1] if before else free[0][1]
    return tgt, track(grip_keys, t)


def render(concept: Path, plate_png: Path, speech: Path, audio: Path, out: Path, frames: tuple[int, int] | None = None,
           stills: bool = False) -> Path:
    out.mkdir(parents=True, exist_ok=True)
    fdir = out / "frames"
    fdir.mkdir(exist_ok=True)
    plate = Image.open(plate_png).convert("RGBA").resize((W * SS, H * SS), Image.LANCZOS)
    rigs = {"ada": build_rig(concept, ADA), "bram": build_rig(concept, BRAM)}
    perfs = performances(speech)
    mugs = {"ada": mug_sprite((214, 150, 140), (int(40 * U), int(44 * U)), -1),
            "bram": mug_sprite((236, 222, 200), (int(40 * U), int(44 * U)), +1)}
    n = int(DURATION * FPS)
    a, b = frames or (0, n)
    if stills:
        rigs["ada"].head.save(out / "layer_ada_head.png")
        rigs["ada"].torso.save(out / "layer_ada_torso.png")
        rigs["bram"].head.save(out / "layer_bram_head.png")
        rigs["bram"].torso.save(out / "layer_bram_torso.png")
    for i in range(a, b):
        frame(i / FPS, plate, rigs, perfs, mugs).save(fdir / f"{i:04d}.png")
    if frames:
        return fdir
    wav = out / "dialogue.wav"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(audio / "ada_line3.wav"), "-i", str(audio / "bram_line1.wav"),
                    "-filter_complex", "[0]adelay=600|600[a];[1]adelay=6300|6300[b];[a][b]amix=inputs=2:normalize=0,apad,atrim=0:10[o]",
                    "-map", "[o]", "-ar", "48000", "-ac", "1", str(wav)], check=True)
    mp4 = out / "flat2d_cafe_shot.mp4"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-framerate", str(FPS), "-i", str(fdir / "%04d.png"), "-i", str(wav),
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "18", "-c:a", "aac", "-b:a", "160k", "-shortest", str(mp4)],
                   check=True)
    return mp4


if __name__ == "__main__":
    args = sys.argv[1:]
    fr = None
    if "--frames" in args:
        i = args.index("--frames")
        a_, b_ = args[i + 1].split(":")
        fr = (int(a_), int(b_))
        del args[i:i + 2]
    st = "--stills" in args
    args = [x for x in args if x != "--stills"]
    print(render(*(Path(x) for x in args[:5]), frames=fr, stills=st))
