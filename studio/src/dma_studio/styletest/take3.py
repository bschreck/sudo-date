"""Implements 13:3:3b, 5:4:20a, 5:4:20b, 5:4:20c, 5:4:20d, 13:3:1e, 13:3:1f.

Flat 2D style test, take 3 (free fixes on take 2): the Nano Banana three-quarter heads with drawn pupils, brows, lids
and a simple mouth set as their own layers, pose changes as short eased smears (the mug travels with its hand), and a
wider drawn table so nothing past the table's ends shows as a colour block.

Run: python -m dma_studio.styletest.take3 WORK_DIR AUDIO_DIR SPEECH_DIR [--frames a:b] [--still T]
"""

from __future__ import annotations

import dataclasses
import itertools
import math
import subprocess
import sys
from dataclasses import dataclass
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage

from . import take2 as T
from .flat2d import blink_amount, sample, track

W, H, SS, FPS = T.W, T.H, T.SS, T.FPS
INK = (40, 39, 40)
MOUTH_DARK = (96, 40, 42)
TOOTH = (250, 247, 240)
TONGUE = (214, 112, 110)
LINE = 11  # NB px: the faces' own interior line weight (nose, smile)

# the drawn table: wider than the café's own so both seated torsos end behind it
TABLE = {"c": (640.0, 582.0), "r": (462.0, 60.0), "rim": 26.0}


@dataclass
class Face:
    eyes: list  # (hull mask bbox, hull mask, pupil centre, pupil radius)
    brows: list  # (rgba sprite, x0, y0)
    mouth: tuple  # centre
    mouth_w: float
    skin: tuple
    lash: bool


FEATURES = {
    "ada": {"eyes": [(760, 715, 900, 805), (975, 712, 1105, 802)], "brows": [(745, 655, 902, 716), (980, 655, 1108, 712)],
            "mouth_erase": (858, 914, 1012, 986), "mouth": (935, 938), "mouth_w": 128, "skin": (920, 905), "lash": True},
    "bram": {"eyes": [(685, 582, 782, 655), (856, 582, 970, 658)], "brows": [(683, 518, 780, 572), (842, 518, 996, 574)],
             "mouth_erase": (750, 781, 892, 809), "mouth": (820, 795), "mouth_w": 118, "skin": (820, 812), "lash": False},
}


def build_head(work: Path, cfg: T.CharCfg) -> tuple[np.ndarray, Face]:
    """The rest image's own head, cut by the grown head zone, with its pupils, brows and mouth painted out."""
    rest = np.asarray(Image.open(work / f"{cfg.poses['rest']}.png").convert("RGB"))
    split = T.head_split(rest, cfg)  # 13:3:1f: cut and faded exactly as the body layers expect
    painted, face = paint_out(rest, cfg)
    return np.dstack([painted, split.alpha]), face


def paint_out(rest: np.ndarray, cfg: T.CharCfg) -> tuple[np.ndarray, Face]:
    """The rest drawing with its pupils, brows and mouth painted out (the face layers redraw them), and the face."""
    rest = rest.copy()
    f = FEATURES[cfg.name]
    skin = tuple(int(v) for v in np.median(rest[f["skin"][1] - 3:f["skin"][1] + 4, f["skin"][0] - 3:f["skin"][0] + 4].reshape(-1, 3), 0))
    dark = rest.astype(int).sum(2) < 260
    eyes = []
    for x0, y0, x1, y1 in f["eyes"]:
        box = rest[y0:y1, x0:x1].astype(int)
        white = box.min(2) > 205
        pts = np.argwhere(white)[:, ::-1].astype(np.int32)
        hull = np.zeros(white.shape, np.uint8)
        cv2.fillConvexPoly(hull, cv2.convexHull(pts), 1)
        whole = hull.astype(bool)
        hull = ndimage.binary_erosion(hull, iterations=2)
        pup = hull & dark[y0:y1, x0:x1]
        cy, cx = np.argwhere(pup).mean(0)
        r = math.sqrt(pup.sum() / math.pi) * 1.02
        sl = rest[y0:y1, x0:x1]
        # painted out with its soft edge too, or a faint ring of the old pupil stays behind the moved one (13:3:3b)
        sl[ndimage.binary_dilation(pup, iterations=4) & whole] = (250, 249, 246)
        eyes.append(((x0, y0, x1, y1), hull, (x0 + cx, y0 + cy), r))
    brows = []
    for x0, y0, x1, y1 in f["brows"]:
        m = dark[y0:y1, x0:x1].copy()
        lab, n = ndimage.label(m)
        if n:
            keep = np.argmax(np.bincount(lab.ravel())[1:]) + 1
            m = lab == keep
        m = ndimage.binary_dilation(m, iterations=2)
        spr = np.dstack([rest[y0:y1, x0:x1], (m * 255).astype(np.uint8)]).copy()
        rest[y0:y1, x0:x1][m] = skin
        brows.append((spr, x0, y0))
    x0, y0, x1, y1 = f["mouth_erase"]
    patch = rest[y0:y1, x0:x1]
    md = patch.astype(int).sum(2) < 300
    md |= (np.abs(patch.astype(int) - np.array([205, 140, 120])).sum(2) < 60)  # Ada's lower-lip blush
    erase = ndimage.binary_dilation(md, iterations=3)
    if f.get("mouth_poly") is not None:
        # a kit's mouth outline (13:3:1d): only what lies inside it is painted out, so a moustache or beard
        # beside or around the mouth survives every mouth swap; an empty outline erases nothing
        pm = Image.new("L", (rest.shape[1], rest.shape[0]), 0)
        if len(f["mouth_poly"]) >= 3:
            ImageDraw.Draw(pm).polygon([tuple(p) for p in f["mouth_poly"]], fill=255)
        erase &= np.asarray(pm)[y0:y1, x0:x1] > 0
    patch[erase] = skin
    return rest, Face(eyes, brows, f["mouth"], f["mouth_w"], skin, f["lash"])


def draw_face(head: np.ndarray, face: Face, look: tuple, lid: float, brow_lift: float, mouth: str) -> np.ndarray:
    """Pupils (clipped to each eye), lids (0 open .. 1 shut), brows lifted by `brow_lift` NB px, one mouth shape."""
    out = head.copy()
    for (x0, y0, x1, y1), hull, (cx, cy), r in face.eyes:
        w, h = x1 - x0, y1 - y0
        im = Image.fromarray(np.ascontiguousarray(out[y0:y1, x0:x1]), "RGBA")
        lay = Image.new("RGBA", (w, h), (0, 0, 0, 0))
        d = ImageDraw.Draw(lay)
        px, py = cx - x0 + look[0], cy - y0 + look[1]
        d.ellipse([px - r, py - r * 1.04, px + r, py + r * 1.04], fill=INK + (255,))
        hr = r * 0.3
        d.ellipse([px + r * 0.22 - hr, py - r * 0.42 - hr, px + r * 0.22 + hr, py - r * 0.42 + hr], fill=(255, 255, 255, 255))
        la = np.asarray(lay).copy()
        la[..., 3] = la[..., 3] * hull
        if lid > 0.02:
            ys = np.nonzero(hull.any(1))[0]
            top, bot = ys.min(), ys.max()
            yl = top + (bot - top + 4) * min(lid, 1.0)
            cover = hull & (np.arange(h)[:, None] <= yl)
            la[cover] = face.skin + (255,)
            cols = np.nonzero(hull.any(0))[0]
            xs = np.linspace(cols.min() - 2, cols.max() + 2, 24)
            mid = (cols.min() + cols.max()) / 2
            half = (cols.max() - cols.min()) / 2 + 2
            bow = 7 if lid > 0.9 else 3
            pts = [(x, min(yl, bot - 2) + bow * (1 - ((x - mid) / half) ** 2)) for x in xs]
            li = Image.fromarray(la, "RGBA")
            ImageDraw.Draw(li).line(pts, fill=INK + (255,), width=LINE, joint="curve")
            if face.lash and lid > 0.9:
                _ex, _ey = pts[-1] if cx > x0 + w * 0.5 or True else pts[0]
                ImageDraw.Draw(li).line([(pts[-1][0], pts[-1][1]), (pts[-1][0] + 10, pts[-1][1] - 6)], fill=INK + (255,), width=LINE - 2)
            la = np.asarray(li)
        im.alpha_composite(Image.fromarray(la, "RGBA"))
        out[y0:y1, x0:x1] = np.asarray(im)
    hi = Image.fromarray(out, "RGBA")
    for spr, x0, y0 in face.brows:
        hi.alpha_composite(Image.fromarray(spr, "RGBA"), (x0, round(y0 - brow_lift)))
    draw_mouth(ImageDraw.Draw(hi), face.mouth, face.mouth_w, mouth)
    return np.asarray(hi)


def draw_mouth(d: ImageDraw.ImageDraw, c: tuple, w: float, shape: str) -> None:
    """closed, small, wide (one tooth band), O, smile."""
    cx, cy = c
    hw = w / 2
    if shape in ("closed", "smile"):
        k = 0.0 if shape == "closed" else 0.16
        pts = [(cx + s * hw * (0.78 if shape == "closed" else 1.0), cy + k * w * (1 - s * s) - k * w * 0.4)
               for s in np.linspace(-1, 1, 17)]
        d.line(pts, fill=INK, width=LINE, joint="curve")
        return
    if shape == "O":
        rx, ry = w * 0.2, w * 0.25
        d.ellipse([cx - rx, cy - ry, cx + rx, cy + ry], fill=MOUTH_DARK, outline=INK, width=LINE - 2)
        return
    rx, h = (hw * 0.62, w * 0.2) if shape == "small" else (hw * 0.92, w * 0.42)
    top = [(cx + s * rx, cy - h * 0.18 - 0.06 * h * s * s) for s in np.linspace(-1, 1, 21)]
    bot = [(cx + s * rx, cy - h * 0.18 + h * math.sqrt(max(0, 1 - s * s))) for s in np.linspace(-1, 1, 21)]
    poly = top + bot[::-1]
    d.polygon(poly, fill=MOUTH_DARK)
    if shape == "wide":
        band = h * 0.24
        tb = [(x, min(yb, yt + band)) for (x, yt), (_, yb) in zip(top, bot)]
        d.polygon(top + tb[::-1], fill=TOOTH)
        tl = [(x, max(yt, yb - h * 0.3)) for (x, yt), (_, yb) in zip(top, bot)]
        d.polygon([p for p in tl[4:-4]] + bot[4:-4][::-1], fill=TONGUE)
    d.polygon(poly, outline=INK, width=LINE - 2)


VISEME = {"X": "smile", "A": "closed", "B": "small", "G": "small", "C": "wide", "D": "wide", "H": "wide", "E": "O", "F": "O"}


# ---------------------------------------------------------------- table and candle

MATERIALS = ("wood", "stone", "chrome")


def _tone(col, f: float) -> np.ndarray:
    return np.clip(np.asarray(col, np.float32) * f, 0, 255)


def texture_top(a: np.ndarray, top: np.ndarray, cx: float, cy: float, rx: float, ry: float, col, material: str,
                k: int, seed: int = 7) -> None:
    """Paint a flat-sticker texture tinted from `col` into `a` (RGB, float) where `top` (bool) marks the table top
    (5:4:23f): wood is a few long darker grain strokes following the top's ellipse with short knots, stone is flat
    lighter and darker speckles, chrome is two soft light reflection bands; every material gets a lighter band along
    the back edge with a thin highlight line just inside the outline. `cx, cy, rx, ry` are the top's ellipse in the
    array's pixels, `k` its supersampling."""
    rng = np.random.default_rng(seed)
    h, w = top.shape
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    u = (xx - cx) / rx
    v = (yy - cy) / ry
    r = np.sqrt(u * u + v * v)  # 1 at the outline
    paint = np.zeros((h, w), np.float32)  # >0 lighter, <0 darker, as a fraction of the base colour
    if material == "wood":
        # grain: elliptical strokes at a few radii, wobbling, broken into long dashes
        ang = np.arctan2(v, u)
        for rr in rng.uniform(0.18, 0.9, 9):
            wob = rr + 0.025 * np.sin(ang * rng.uniform(3, 7) + rng.uniform(0, 6)) + 0.012 * np.sin(ang * 17)
            line = np.abs(r - wob) * ry < 1.5 * k
            dash = np.sin(ang * rng.uniform(2, 5) + rng.uniform(0, 6)) > -0.2
            paint[line & dash] = -0.16
        for _ in range(3):  # knots
            a0, r0 = rng.uniform(0, 2 * np.pi), rng.uniform(0.3, 0.8)
            kx, ky = cx + rx * r0 * np.cos(a0), cy + ry * r0 * np.sin(a0)
            e = ((xx - kx) / (9 * k)) ** 2 + ((yy - ky) / (3.2 * k)) ** 2
            paint[(e > 0.55) & (e < 1.0)] = -0.13
    elif material == "stone":
        n = int(top.sum() / (90 * k * k))
        ys, xs = np.nonzero(top)
        pick = rng.integers(0, len(ys), n) if len(ys) else []
        for i, j in enumerate(pick):
            rad = rng.uniform(1.0, 2.6) * k
            m = ((xx[ys[j] - 8 * k:ys[j] + 8 * k, xs[j] - 8 * k:xs[j] + 8 * k] - xs[j]) ** 2
                 + (yy[ys[j] - 8 * k:ys[j] + 8 * k, xs[j] - 8 * k:xs[j] + 8 * k] - ys[j]) ** 2) < rad * rad
            sl = paint[ys[j] - 8 * k:ys[j] + 8 * k, xs[j] - 8 * k:xs[j] + 8 * k]
            sl[m[:sl.shape[0], :sl.shape[1]]] = 0.12 if i % 3 == 0 else -0.1
    elif material == "chrome":
        for x0, wd in ((-0.45, 0.10), (0.15, 0.05)):
            paint[np.abs(u - x0 - 0.25 * v) < wd] = 0.22
    # a lighter band along the back edge, and a thin highlight line just inside the outline there
    back = (v < 0) & (r > 0.78)
    paint[back] = np.maximum(paint[back], 0.07)
    hl = (v < -0.15) & (np.abs(r - 0.93) * ry < 0.9 * k) & (np.abs(u) < 0.8)
    paint[hl] = 0.2
    f = 1 + paint
    a[top] = np.clip(np.asarray(col, np.float32) * f[top, None] + (f[top, None] > 1) * 18 * paint[top, None], 0, 255)


def texture_lip(a: np.ndarray, lip: np.ndarray, col, material: str, k: int, top_y: float, bot_y: float) -> None:
    """The table's front lip (5:4:23f): darker toward its bottom edge, chrome with a bright stripe along it."""
    h, w = lip.shape
    yy = np.mgrid[0:h, 0:w][0].astype(np.float32)
    t = np.clip((yy - top_y) / max(bot_y - top_y, 1), 0, 1)
    f = 1 - 0.14 * (t > 0.62)
    if material == "chrome":
        f = f + 0.3 * (np.abs(t - 0.3) < 0.1)
    elif material == "wood":
        f = f - 0.06 * (np.abs(t - 0.32) < 0.035)
    a[lip] = np.clip(np.asarray(col, np.float32) * f[lip, None], 0, 255)


def table_layers(bg: Image.Image, top_rgb: tuple | None = None, candle: str = "plate",
                 material: str = "wood") -> tuple[np.ndarray, np.ndarray, Image.Image]:
    """(table RGBA, under-table shade, candle RGBA) on the 2x canvas: a wider drawn table in the café art's own
    colours and line weight, and the café's candle lifted out to stand on it. A scene (5:4:23a) may give the top's
    colour (else it is sampled where the plate's own table stands) and a `drawn` candle (a flat drawn flame instead
    of the plate's) or `none`."""
    b = np.asarray(bg).astype(int)
    k = SS
    top_col = tuple(int(v) for v in (top_rgb or np.median(b[575 * k:585 * k, 420 * k:470 * k].reshape(-1, 3), 0)))
    rim_col = tuple(int(v * 0.8) for v in top_col)
    ped_col = tuple(int(v * 0.62) for v in top_col)
    cx, cy = TABLE["c"]
    rx, ry = TABLE["r"]
    rim = TABLE["rim"]
    lw = 4 * k
    im = Image.new("RGBA", (W * k, H * k), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    d.rectangle([(cx - 22) * k, (cy + 20) * k, (cx + 22) * k, H * k], fill=ped_col, outline=INK, width=lw)
    d.ellipse([(cx - rx) * k, (cy - ry + rim) * k, (cx + rx) * k, (cy + ry + rim) * k], fill=rim_col, outline=INK, width=lw)
    d.rectangle([(cx - rx) * k + lw // 2, cy * k, (cx + rx) * k - lw // 2, (cy + rim) * k], fill=rim_col)
    d.line([((cx - rx) * k + lw // 2, cy * k), ((cx - rx) * k + lw // 2, (cy + rim) * k)], fill=INK, width=lw)
    d.line([((cx + rx) * k - lw // 2, cy * k), ((cx + rx) * k - lw // 2, (cy + rim) * k)], fill=INK, width=lw)
    d.ellipse([(cx - rx) * k, (cy - ry) * k, (cx + rx) * k, (cy + ry) * k], fill=top_col, outline=INK, width=lw)
    if material in MATERIALS:  # texture inside the drawn fills, outlines untouched (5:4:23f)
        px = np.asarray(im).copy()
        rgb = px[..., :3].astype(np.float32)
        top_m = np.all(px[..., :3] == top_col, axis=2) & (px[..., 3] > 0)
        lip_m = np.all(px[..., :3] == rim_col, axis=2) & (px[..., 3] > 0)
        texture_top(rgb, top_m, cx * k, cy * k, rx * k, ry * k, top_col, material, k)
        texture_lip(rgb, lip_m, rim_col, material, k, cy * k, (cy + ry + rim) * k)
        px[..., :3] = rgb.astype(np.uint8)
        im = Image.fromarray(px, "RGBA")
    # candle: drawn standing on the table, under the café art's own flame
    # the café art's candle: centre x 640, wax top at y 490, flame in (625, 445)-(656, 488) (screen px)
    x0, y0, x1, y1 = 625 * k, 445 * k, 656 * k, 488 * k
    box = b[y0:y1, x0:x1]
    flame = (box[..., 0] > 190) & (box[..., 2] < 200) & (box[..., 0] - box[..., 2] > 40)
    fcx, cw, ctop, fbot = 640 * k, 31 * k, 492 * k, 488 * k
    fm = ndimage.binary_dilation(flame, iterations=2)
    candle_im = Image.new("RGBA", (W * k, H * k), (0, 0, 0, 0))
    cd = ImageDraw.Draw(candle_im)
    cbase = (cy - 18) * k
    wax, wax_top = (240, 228, 204), (250, 243, 226)
    cd.rounded_rectangle([fcx - cw, ctop, fcx + cw, cbase], radius=6 * k, fill=wax, outline=INK, width=lw)
    cd.ellipse([fcx - cw, ctop - 7 * k, fcx + cw, ctop + 7 * k], fill=wax_top, outline=INK, width=lw)
    cd.line([(fcx, ctop - 1 * k), (fcx, fbot + 2 * k)], fill=INK, width=3 * k)
    if candle == "plate":
        fl = np.zeros((H * k, W * k, 4), np.uint8)
        fl[y0:y1, x0:x1, :3] = box
        fl[y0:y1, x0:x1, 3] = fm * 255
        candle_im.alpha_composite(Image.fromarray(fl, "RGBA"))
    else:  # a flat drawn flame: an outlined orange teardrop with a pale yellow core, over the wick
        fx, fb, fh, fw = fcx, fbot + 1 * k, 38 * k, 11 * k
        side = [(fx + fw * math.sin(math.pi * u) * (0.55 + 0.45 * u), fb - fh + fh * u) for u in np.linspace(0.05, 1, 12)]
        outer = [(fx, fb - fh)] + side + [(2 * fx - x, y) for x, y in reversed(side)]
        cd.polygon(outer, fill=(250, 150, 60), outline=INK, width=3 * k)
        cd.polygon([(fx + (x - fx) * 0.5, fb - (fb - y) * 0.55) for x, y in outer], fill=(255, 232, 140))
    lit = candle != "none"
    candle_px = np.asarray(candle_im) if lit else np.zeros((H * k, W * k, 4), np.uint8)
    cx_c = fcx / k
    glow = Image.new("L", (W * k, H * k), 0)
    if lit:
        ImageDraw.Draw(glow).ellipse([(cx_c - 62) * k, (cy - 30) * k, (cx_c + 62) * k, (cy - 4) * k], fill=90)
    t = np.asarray(im).astype(np.float32)
    g = cv2.GaussianBlur(np.asarray(glow).astype(np.float32), (0, 0), 10 * k)[..., None] / 255
    t[..., :3] = t[..., :3] * (1 - g * 0.5) + np.array([255, 200, 130]) * g * 0.5
    yy, xx = np.mgrid[0:H * k, 0:W * k].astype(np.float32) / k
    inside = np.clip(1 - ((xx - cx) / rx) ** 2, 0, None)
    edge = cy + ry * np.sqrt(inside) + rim - 2
    below = (yy - edge).clip(0, None)
    sh = ((yy > edge) & (inside > 0)).astype(np.float32) * (0.12 + 0.38 * np.exp(-below / 45))
    under = 1 - cv2.GaussianBlur(sh, (0, 0), 6 * k)  # soft: darkest just under the rim, fading toward the floor
    return t.astype(np.uint8), under, Image.fromarray(candle_px, "RGBA")


# ---------------------------------------------------------------- pose changes as smears

SWAP = 0.2  # 6 frames: 2 outgoing, 2 in-between, 2 incoming


MIDS = {frozenset(("rest", "raise")): "mid", frozenset(("hold", "sip")): "mid_sip"}


def shown(rig: T.Rig, p0: str, p1: str, u: float) -> str:
    """Held drawings through a swap: the outgoing pose, then a drawn in-between where there is one, then the new pose."""
    mid = MIDS.get(frozenset((p0, p1)))
    if p0 == p1 or mid not in rig.poses:
        return p1 if u >= 0.5 else p0
    return p0 if u < 0.3 else mid if u < 0.75 else p1


def smear(rig: T.Rig, kind: str, p0: str, p1: str, u: float, cache: dict) -> np.ndarray:
    """A clean held-drawing swap at the midpoint of the swap window (limited-animation style); in-between slides
    ghosted the arms and tore the torso, so the body bob carries the motion instead."""
    a, b = getattr(rig.poses[p0], kind), getattr(rig.poses[p1], kind)
    if p0 == p1 or u <= 0:
        return a
    if u >= 1:
        return b
    return getattr(rig.poses[shown(rig, p0, p1, u)], kind)


def pose_at(name: str, t: float) -> tuple[str, str, float]:
    s = T.SCHED[name]
    for (t0, p0), (t1, p1) in itertools.pairwise(s):
        if t < t1 - SWAP:
            return p0, p0, 0.0
        if t < t1:
            return p0, p1, (t - (t1 - SWAP)) / SWAP
    return s[-1][1], s[-1][1], 0.0


# gaze (NB px offsets of the pupils): toward the partner, down to the mug around pick-ups and the sip
LOOK = {
    "ada": [(0, (6.0, 0.0)), (6.5, (6.0, 0.0)), (6.75, (4.0, 12.0)), (7.2, (4.0, 12.0)), (7.45, (7.0, 0.0)), (10, (7.0, 0.0))],
    "bram": [(0, (-6.0, 0.0)), (1.35, (-6.0, 0.0)), (1.5, (-5.0, 13.0)), (1.95, (-5.0, 13.0)), (2.1, (-6.0, 0.0)),
             (3.9, (-6.0, 0.0)), (4.05, (-5.0, 12.0)), (4.3, (-5.0, 12.0)), (4.45, (-7.0, 0.0)), (10, (-7.0, 0.0))],
}


def frame(t, bg, table, under, candle, rigs, heads, acts, cache) -> Image.Image:
    laps, bodies, fronts, overs, _head_ims = [], [], [], [], []
    for name, rig in rigs.items():
        cfg, act = rig.cfg, acts[name]
        p0, p1, u = pose_at(name, t)
        speaking = sample(act.speech, t, None) is not None
        bob = T.pulse(t, act.stress) if speaking else 0.0
        breathe = math.sin(2 * math.pi * 0.25 * t + (0 if name == "ada" else 1.9))
        lean = track(act.lean, t) * (1 if name == "ada" else -1)
        since = min((t - t1 for t1, _ in T.SCHED[name][1:] if t1 - SWAP / 2 <= t), default=9.0)
        settle = 3.0 * math.exp(-since / 0.08) * math.cos(since * 30) if since < 0.4 else 0.0
        dy = 2.2 * bob + 0.9 * breathe + settle
        cur = shown(rig, p0, p1, u)
        line = rig.lines[cur]
        piv = (cfg.x_at[1], cfg.band_to)
        body = smear(rig, "body", p0, p1, u, cache)
        laps.append(T.to_screen(rig.poses[cur].lap, cfg, line, 0, dy, -lean, piv))
        fronts.append(T.to_screen(smear(rig, "front", p0, p1, u, cache), cfg, line, 0, dy, -lean, piv))
        if rig.poses[cur].over_head is not None:
            overs.append(T.to_screen(rig.poses[cur].over_head, cfg, line, 0, dy, -lean, piv))
        head, face = heads[name]
        sipping = name == "bram" and cur == "sip"
        bl = blink_amount(t, act.blinks)
        lid = 0.6 if sipping else (1.0 if bl >= 0.7 else 0.45 if bl > 0.3 else 0.0)  # snap: no wink-like half states
        mouth = "closed" if sipping else VISEME[sample(act.speech, t, "X")]
        if name == "bram" and mouth == "smile" and not speaking:
            mouth = "smile"
        brow = 9.0 * bob + (6.0 if speaking else 0.0) * 0.5
        hd = draw_face(head, face, track(LOOK[name], t), lid, brow, mouth)
        tilt = track(act.look_tilt, t) * 0.6 + 1.8 * bob * (1 if name == "ada" else -1)
        pv = cfg.nb_chin
        R = cv2.getRotationMatrix2D(pv, tilt, 1.0)
        R[1, 2] += 2.0 * bob / cfg.scale
        hl = cv2.warpAffine(hd, R, (hd.shape[1], hd.shape[0]), flags=cv2.INTER_LINEAR, borderValue=(0, 0, 0, 0))
        pad = np.zeros((body.shape[0] - hl.shape[0], hl.shape[1], 4), np.uint8)
        bh = Image.fromarray(np.ascontiguousarray(body), "RGBA")
        bh.alpha_composite(Image.fromarray(np.vstack([hl, pad]), "RGBA"))  # one silhouette, so the rim tint skips the neck join
        bodies.append(T.rim(T.to_screen(np.asarray(bh), cfg, line, 0, dy, -lean, piv)))
    cv = bg.copy().convert("RGBA")
    for lp in laps:
        cv.alpha_composite(lp)
    c = np.asarray(cv).astype(np.float32)
    c[..., :3] *= under[..., None] ** np.array([1.0, 1.08, 1.2], np.float32)  # warm shade, not grey
    cv = Image.fromarray(c.astype(np.uint8), "RGBA")
    tab = table.astype(np.float32)
    shade = np.ones(tab.shape[:2], np.float32)
    ta = tab[..., 3] / 255
    for f in fronts:
        shade *= T.contact_shadow(f, ta)
    tab[..., :3] *= shade[..., None]
    cv.alpha_composite(Image.fromarray(tab.astype(np.uint8), "RGBA"))
    cv.alpha_composite(candle)
    for b in bodies:
        cv.alpha_composite(b)
    for f in fronts:
        cv.alpha_composite(T.rim(f, 0.22))
    for o in overs:
        cv.alpha_composite(o)
    return cv.resize((W, H), Image.LANCZOS).convert("RGB")


def render(work: Path, audio: Path, speech: Path, frames=None, still=None) -> Path:
    out = work / "take3"
    fdir = out / "frames"
    fdir.mkdir(parents=True, exist_ok=True)
    bg, _, _ = T.background(work)
    table, under, candle = table_layers(bg)
    ada = dataclasses.replace(T.ADA, poses={**T.ADA.poses, "mid": "ada_mid"})
    bram = dataclasses.replace(T.BRAM, poses={**T.BRAM.poses, "mid": "bram_mid2", "mid_sip": "bram_mid_sip"})
    rigs = {"ada": T.make_rig(work, ada), "bram": T.make_rig(work, bram)}
    heads = {"ada": build_head(work, T.ADA), "bram": build_head(work, T.BRAM)}
    acts = T.acting(audio, speech)
    cache: dict = {}
    args = (bg, table, under, candle, rigs, heads, acts, cache)
    if still is not None:
        p = out / f"still_{still:.2f}.png"
        frame(still, *args).save(p)
        return p
    n = int(T.DURATION * FPS)
    a, b = frames or (0, n)
    for i in range(a, b):
        frame(i / FPS, *args).save(fdir / f"{i:04d}.png")
    if frames:
        return fdir
    wav = T.dialogue_mix(audio, out / "dialogue.wav")
    mp4 = out / "flat2d_cafe_shot_v4.mp4"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-framerate", str(FPS), "-i", str(fdir / "%04d.png"), "-i", str(wav),
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-preset", "slow", "-c:a", "aac", "-b:a", "128k",
                    "-movflags", "+faststart", "-shortest", str(mp4)], check=True)
    return mp4


if __name__ == "__main__":
    args = sys.argv[1:]
    fr = st = None
    if "--frames" in args:
        i = args.index("--frames")
        fr = tuple(int(v) for v in args[i + 1].split(":"))
        del args[i:i + 2]
    if "--still" in args:
        i = args.index("--still")
        st = float(args[i + 1])
        del args[i:i + 2]
    print(render(Path(args[0]), Path(args[1]), Path(args[2]), fr, st))


def three_way(work: Path, v2: Path, v3: Path, dest: Path, labels=("Take 3", "Take 4")) -> Path:
    """Concept 7 still | take 2 | take 3, 640x360 each, labelled, with v3's sound."""
    tmp = dest.parent / "three_way_parts"
    tmp.mkdir(parents=True, exist_ok=True)
    from PIL import ImageFont
    try:
        font = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 22)
    except OSError:
        font = ImageFont.load_default()

    def label(im: Image.Image, text: str) -> Image.Image:
        d = ImageDraw.Draw(im)
        _, _, x1, y1 = d.textbbox((12, 10), text, font=font)
        d.rectangle([0, 0, x1 + 12, y1 + 10], fill=(28, 24, 22, 230))
        d.text((12, 10), text, font=font, fill=(245, 240, 232, 255))
        return im

    c = Image.open(work / "in/concept/flat2d_s23.png").convert("RGB")
    c = c.resize((round(c.width * 360 / c.height), 360), Image.LANCZOS)
    panel = Image.new("RGBA", (640, 360), (236, 233, 226, 255))
    panel.paste(c, ((640 - c.width) // 2, 0))
    label(panel, "Concept 7 (still)").convert("RGB").save(tmp / "concept.png")
    for name, text in zip(("l2", "l3"), labels):
        label(Image.new("RGBA", (640, 360), (0, 0, 0, 0)), text).save(tmp / f"{name}.png")
    fc = ("[1:v]scale=640:360,setsar=1[a];[2:v]scale=640:360,setsar=1[b];[a][3:v]overlay=0:0[a2];[b][4:v]overlay=0:0[b2];"
          "[0:v][a2][b2]hstack=inputs=3[v]")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-loop", "1", "-framerate", str(FPS), "-i", str(tmp / "concept.png"),
                    "-i", str(v2), "-i", str(v3), "-i", str(tmp / "l2.png"), "-i", str(tmp / "l3.png"), "-filter_complex", fc,
                    "-map", "[v]", "-map", "2:a", "-t", str(T.DURATION), "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "23",
                    "-preset", "slow", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart", str(dest)], check=True)
    return dest
