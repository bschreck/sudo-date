"""Implements 13:3:3b, 5:4:20a, 5:4:20d, 13:3:1e, 13:3:1f, 13:4:2c.

Flat 2D style test, take 2: concept 7's own heads (with Ideogram-edited mouths and blink) on seated three-quarter
bodies with drawn arm poses (Nano Banana Pro), over the café's `table_close` view redrawn flat. Layers, back to front:
café, bodies (continued down past the table), the table, forearms/hands/mugs, heads.

Run: python -m dma_studio.styletest.take2 WORK_DIR AUDIO_DIR SPEECH_DIR [--frames a:b] [--still T]
"""

from __future__ import annotations

import itertools
import json
import math
import subprocess
import sys
import wave
from dataclasses import dataclass
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageDraw, ImageFilter
from scipy import ndimage

from . import faces
from .flat2d import blink_amount, ease, sample, track, visemes

FPS = 30
DURATION = 10.0
W, H = 1280, 720
SS = 2
A0, B0 = 0.6, 6.3
CANDLE = (640, 470)  # screen px
WARM = np.array([255, 176, 104], float)

# table top in screen px: ellipse centre, radii; rim depth below the top surface
TABLE = {"c": (640.0, 593.0), "r": (334.0, 54.0), "rim": 22.0}


@dataclass
class CharCfg:
    name: str
    poses: dict  # pose -> image file
    concept_chin: tuple  # concept px
    nb_chin: tuple  # rest image px
    head_cut: list  # polygon in rest px around the drawn head, erased so concept 7's head replaces it
    scale: float  # screen px per NB px
    band_to: float  # screen y of the band line at the char's x centre
    x_at: tuple  # (NB x, screen x)
    head_poly_concept: list  # concept px
    sip_front: list | None = None  # polygon (rest px) drawn over the head in the sip pose


ADA_POLY = [(40, 0), (300, 0), (300, 222), (216, 226), (204, 237), (190, 244), (172, 247), (155, 244), (140, 237),
            (128, 226), (40, 222)]
BRAM_POLY = [(20, -40), (345, -40), (345, 190), (232, 192), (222, 197), (210, 202), (195, 207), (175, 210), (155, 207),
             (140, 202), (128, 197), (118, 192), (20, 190)]

ADA = CharCfg("ada", {"rest": "seat_ada", "raise": "ada_raise", "hold": "ada_hold"}, (401, 247), (930, 1048),
              [(400, 640), (520, 380), (700, 290), (1000, 320), (1170, 470), (1250, 700), (1230, 900), (1130, 965), (1010, 1000), (940, 1058), (860, 1012), (700, 965), (560, 945), (420, 885), (385, 700)], 0.29, 548, (1310, 498),
              [(x + 229, y) for x, y in ADA_POLY])
BRAM = CharCfg("bram", {"rest": "seat_bram", "hold": "bram_hold", "sip": "bram_sip", "raise": "bram_raise"}, (733, 210),
               (950, 940), [(640, 300), (700, 150), (900, 140), (1150, 210), (1260, 380), (1240, 700), (1160, 760), (1100, 800), (1000, 900), (900, 952), (800, 930), (720, 860), (670, 700)], 0.29, 552,
               (560, 790), [(x + 558, y) for x, y in BRAM_POLY],
               sip_front=[(450, 800), (600, 730), (780, 742), (900, 790), (926, 1000), (860, 1080), (640, 1130),
                          (450, 1120)])


# ---------------------------------------------------------------- body layers

def _alpha(rgb: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """(character alpha, green-table mask) of a Nano Banana sheet."""
    a = rgb.astype(int)
    green = (a[..., 1] > 150) & (a[..., 0] < 120) & (a[..., 2] < 120)
    green |= (a[..., 1] > 90) & (a[..., 0] < 70) & (a[..., 2] < 70) & (a[..., 1] > a[..., 0] * 1.8)
    bg = np.abs(a - a[6, 6]).sum(2) < 36
    lab, _ = ndimage.label(bg)
    border = set(np.unique(np.concatenate([lab[0], lab[:, 0], lab[:, -1]]))) - {0}
    outside = np.isin(lab, list(border))
    gl, _ = ndimage.label(green)
    big = [i for i, n in enumerate(np.bincount(gl.ravel())) if i and n > 30]
    # Only the band and what it shows through (a mug handle's hole) is green: a green-like fill far above it, such as a
    # kit's mint colour scheme (13:3:3b), is the character's, or the band line is fitted to the body.
    base = set(np.unique(gl[-1])) - {0}
    if base:
        top = min(int(np.nonzero((gl == i).any(1))[0][0]) for i in base)
        objs = ndimage.find_objects(gl)
        big = [i for i in big if i in base or objs[i - 1][0].start >= top - 10]
    green = np.isin(gl, big)
    green = ndimage.binary_dilation(green, iterations=2)
    char = ~(outside | green)
    char = ndimage.binary_opening(char, iterations=1)
    return char, green


def _band_line(char: np.ndarray, green: np.ndarray) -> tuple[float, float]:
    """y = m x + b of the green band's top edge, fitted where background sits directly above it."""
    xs, ys = [], []
    for x in range(0, green.shape[1], 8):
        col = np.nonzero(green[:, x])[0]
        if len(col) and not char[max(col[0] - 30, 0), x]:
            xs.append(x)
            ys.append(col[0])
    m, b = np.polyfit(xs, ys, 1)
    # snapped (13:14:10r): on a level band the exact fit is a whole row, and LAPACK's least squares lands a few 1e-13
    # px either side of it, by machine, which moved the body's seam and the lap by a row against any other fit
    return round(float(m), 10), round(float(b), 6)


def _drop_band_edge(char: np.ndarray, m: float, b: float) -> np.ndarray:
    """The band's own dark top edge is not the character: drop it wherever background sits just above it."""
    char = char.copy()
    for x in range(char.shape[1]):
        y = round(m * x + b)
        if y - 30 >= 0 and not char[y - 30, x]:
            char[max(y - 30, 0):y + 3, x] = False
    return char


def _lap(img: np.ndarray, body_m: np.ndarray, m: float, b: float) -> np.ndarray:
    """The torso continued straight down below the band in the coat's main colour with its outer outline: hidden by
    the table, seen past its ends and under it."""
    h, w = body_m.shape
    lap = np.zeros((h, w, 4), np.uint8)
    cols = [x for x in range(w) if 0 < int(m * x + b) - 34 < h and body_m[int(m * x + b) - 34, x]]
    if not cols:
        return lap
    x0, x1 = min(cols), max(cols)
    samp = np.array([img[int(m * x + b) - 34, x] for x in cols]).astype(int)
    coat = samp[(samp.sum(1) > 250) & (samp.min(1) < 190)]
    if not len(coat):  # a white or black outfit: fall back to anything brighter than the ink, then to every sample
        coat = samp[samp.sum(1) > 250] if (samp.sum(1) > 250).any() else samp
    q = (coat // 16) * 16
    keys, cnt = np.unique(q, axis=0, return_counts=True)
    main = coat[(q == keys[cnt.argmax()]).all(1)].mean(0)
    ink = np.array([44, 44, 44])
    for x in range(x0, x1 + 1):
        y0 = int(m * x + b) - 20  # under the band's removed top edge too
        lap[y0:, x, :3] = ink if (x - x0 < 9 or x1 - x < 9) else main
        lap[y0:, x, 3] = 255
    return lap


def _align(ref: np.ndarray, img: np.ndarray, rows: int) -> np.ndarray:
    """Translate `img` onto `ref` by phase correlation of their top `rows` (head and shoulders)."""
    g0 = cv2.cvtColor(ref[:rows], cv2.COLOR_RGB2GRAY).astype(np.float32)
    g1 = cv2.cvtColor(img[:rows], cv2.COLOR_RGB2GRAY).astype(np.float32)
    (dx, dy), _ = cv2.phaseCorrelate(g0, g1)
    M = np.float32([[1, 0, -dx], [0, 1, -dy]])
    return cv2.warpAffine(img, M, (img.shape[1], img.shape[0]), flags=cv2.INTER_NEAREST, borderValue=tuple(int(v) for v in img[6, 6]))


@dataclass
class Pose:
    body: np.ndarray  # RGBA: body above the band
    lap: np.ndarray  # RGBA: the torso continued down below the band, behind the table
    front: np.ndarray  # RGBA: what lies on the table (forearms, hands, mug)
    over_head: np.ndarray | None  # RGBA drawn over the head (the sip's mug and hand)


HEAD_OVERLAP = 8  # NB px the body layer reaches under the head layer's edge
SEAM_DEPTH = 48  # NB px under the band's top line within which the band's green ends a seam piece (13:3:3b)
SEAM_OVERLAP = 6  # NB px the body layer reaches under the table-top layer (forearms, hands, mug)
HEAD_FEATHER = 24  # NB px over which the head layer fades in from its cut through the body (13:3:1f)
OUTLINE_REACH = 0.02  # of the drawing's height: past the thickest drawn outline (0.9%, 13:3:2d) and the cut's gap
HEAD_TURN_MAX = 7.0  # degrees: more than the renderers ever turn a head (5:4:21k's tilts, shifts, sway, nods add to ~6.2)


@dataclass
class HeadSplit:
    """How a rest drawing is split into the moving head and the body under it (13:3:1e, 13:3:1f)."""
    zone: np.ndarray  # bool: the grown head cut, what the head layer may hold
    alpha: np.ndarray  # uint8: the head layer's alpha (the zone's figure, faded in from the cut through the body)
    under: np.ndarray  # bool: the head's pixels the body layer keeps under the head's cut through the body
    core: np.ndarray  # bool: what the body layer leaves out for the head (the zone shrunk by HEAD_OVERLAP, less `under`)


def head_split(rest: np.ndarray, cfg: CharCfg) -> HeadSplit:
    """Implements 13:3:1f. The head is cut along its outline where background lies beyond it, and through the figure
    where the figure goes on below it (a neck, or the body of a one-shape character whose head and body are one
    drawing). A head turn moves each point of that cut by its distance from the chin pivot times the angle, which on a
    one-shape body is tens of px at the far ends, so along the cut through the figure the body keeps the drawing's own
    pixels under the head out to HEAD_FEATHER plus that reach at HEAD_TURN_MAX, and the head fades in over HEAD_FEATHER
    from the cut: a turned head shows the drawing there instead of a hole, and no hard edge. What the body keeps there
    is the head's own pixels, its pupils, brows and mouth painted out as on the head layer (`build_poses`)."""
    hm = Image.new("L", (rest.shape[1], rest.shape[0]), 0)
    ImageDraw.Draw(hm).polygon(cfg.head_cut, fill=255)
    zone = np.asarray(hm) > 0
    grown = ndimage.binary_dilation(zone, iterations=28)
    grown[int(np.nonzero(zone.any(1))[0].max()) - 150:] = False  # grow the hair and ears, not the collar
    zone |= grown
    char, _ = _alpha(rest)
    head = zone & char
    # the head's edge where the figure goes on below it (a neck, a body, a mug's handle), not where only the drawn
    # outline that the head zone (cut a little inside it, 13:3:1d) leaves round a head set against the background lies
    inside = ndimage.distance_transform_edt(char)
    thick = OUTLINE_REACH * rest.shape[0]
    body = char & ~zone & (ndimage.distance_transform_edt(~zone) > thick)
    cut = head & (ndimage.distance_transform_edt(~body) <= thick + 4) if body.any() else np.zeros_like(head)
    under = np.zeros_like(head)
    alpha = head.astype(np.float32)
    if cut.any():
        d = ndimage.distance_transform_edt(~cut)
        yy, xx = np.mgrid[0:rest.shape[0], 0:rest.shape[1]].astype(np.float32)
        rx, ry = xx - cfg.nb_chin[0], yy - cfg.nb_chin[1]
        r = np.hypot(rx, ry)
        reach = r * math.tan(math.radians(HEAD_TURN_MAX))
        under = head & (d < HEAD_FEATHER + reach + HEAD_OVERLAP)
        # but not where a turn would carry the head's own outline off it: the body's copy would stay behind as a
        # ghost outline (a hat brim, a bow, the scallops of a cloud). How far the outline moves across itself is
        # the reach times how square the turn's direction (across the radius from the chin) meets the outline,
        # so an outline the turn slides along (a body's sides level with the chin) keeps its copy and stays whole
        gy, gx = np.gradient(ndimage.gaussian_filter(inside, 3.0))
        across = np.abs(gx * -ry + gy * rx) / np.maximum(np.hypot(gx, gy) * r, 1e-6)
        # (always kept within the head's fade from the cut, so wherever the head is see-through the drawing is under
        # it: where the cut meets the outline the two outlines then cross-fade instead of leaving a notch)
        under &= (inside > reach * across + 4) | (d < HEAD_FEATHER + HEAD_OVERLAP)
        del xx, yy, rx, ry, r, gx, gy, across
        alpha = np.where(under, np.clip(d / HEAD_FEATHER, 0.0, 1.0), alpha) * head
    core = ndimage.binary_erosion(zone, iterations=HEAD_OVERLAP) & ~under
    return HeadSplit(zone, np.round(alpha * 255).astype(np.uint8), under, core)


def build_poses(work: Path, cfg: CharCfg) -> dict[str, Pose]:
    rest = np.asarray(Image.open(work / f"{cfg.poses['rest']}.png").convert("RGB"))
    out = {}
    split = head_split(rest, cfg)
    head_zone, head_core = split.zone, split.core
    from . import take3  # the head layer's own pixels, its pupils, brows and mouth painted out (13:3:1f)

    under_rgb = take3.paint_out(rest, cfg)[0] if cfg.name in take3.FEATURES else rest
    for pose, fname in cfg.poses.items():
        img = np.asarray(Image.open(work / f"{fname}.png").convert("RGB"))
        if pose != "rest":
            img = _align(rest, img, 1000)
        char, green = _alpha(img)
        m, b = _band_line(char, green)
        yy, xx = np.mgrid[0:img.shape[0], 0:img.shape[1]]
        char = _drop_band_edge(char, m, b)
        below = yy >= (m * xx + b)
        edge = np.zeros_like(char)
        for x in range(img.shape[1]):  # the band's own top edge, where it runs between hands and mugs
            y = round(m * x + b)
            if y + 26 < img.shape[0] and green[y + 26, x]:
                edge[max(y - 16, 0):y + 6, x] = True
            # and whatever lies on the band's top line with the band right under it, down to that green: pieces of a
            # bottom outline left there are drawn as dashes along the table's edge (13:3:3b), while a mug or a
            # mitten resting on the table reaches further down and keeps its outline
            g = np.flatnonzero(green[y:y + SEAM_DEPTH, x]) if 0 <= y < img.shape[0] else []
            if len(g):
                edge[max(y - 16, 0):y + int(g[0]), x] = True
        # the body runs a few px on under the head's edge: the head layer is warped (tilt, bob) with soft edges,
        # and two layers that only abut leave a see-through seam along the neck (13:3:1e)
        # and a few px on under what rests on the table: two layers cut along the same line, each soft-edged when
        # drawn to the screen, left a light seam across a held mug at the table's top (13:3:3b)
        body_m = char & ~(yy >= m * xx + b + SEAM_OVERLAP) & ~head_core & ~edge
        if pose == "sip":  # the raised arm stays; only the head itself is replaced
            sm = Image.new("L", (img.shape[1], img.shape[0]), 0)
            ImageDraw.Draw(sm).polygon(cfg.sip_front, fill=255)
            sip_m = (np.asarray(sm) > 0) & char
            body_m |= sip_m & head_zone
        # under the head's cut through the figure the body keeps the rest drawing's own pixels, the head's, so a turned
        # head uncovers the drawing it was cut from (13:3:1f); the sip's hand and mug over the head stay the sip's
        keep = split.under & ~sip_m if pose == "sip" else split.under
        img = img.copy()
        img[keep] = under_rgb[keep]
        body_m |= keep
        pad = 600
        img = np.vstack([img, np.repeat(img[-1:], pad, 0)])
        char = np.vstack([char, np.zeros((pad, char.shape[1]), bool)])
        below = np.vstack([below, np.ones((pad, below.shape[1]), bool)])
        edge = np.vstack([edge, np.zeros((pad, edge.shape[1]), bool)])
        body_m = np.vstack([body_m, np.zeros((pad, body_m.shape[1]), bool)])
        body = np.dstack([img, body_m.astype(np.uint8) * 255])
        lap = _lap(img, body_m, m, b)
        front_m = char & below & ~edge
        front = np.dstack([img, front_m.astype(np.uint8) * 255])
        over = None
        if pose == "sip":
            om = np.vstack([sip_m, np.zeros((pad, char.shape[1]), bool)])
            over = np.dstack([img, om.astype(np.uint8) * 255])
        out[pose] = Pose(body, lap, front, over)
    return out


# ---------------------------------------------------------------- heads

HEAD_BOX = (296, 0, 840, 276)  # concept px; faces_base starts 36 px lower


def build_heads(work: Path) -> dict:
    """Per character: {(eyes, mouth): RGBA head at 3x concept} for eyes open/blink and every mouth shape."""
    concept = Image.open(work / "in/concept/flat2d_s23.png").convert("RGB")
    big = concept.crop(HEAD_BOX).resize(((HEAD_BOX[2] - HEAD_BOX[0]) * 3, HEAD_BOX[3] * 3), Image.LANCZOS)
    base = np.asarray(big).copy()
    off = (0, 36 * 3)
    fb = Image.open(work / "faces_base.png")

    def region(name: str, boxes) -> tuple[np.ndarray, np.ndarray]:
        v = np.asarray(Image.open(work / f"face_{name}.png").convert("RGB").resize(fb.size, Image.LANCZOS))
        m = np.zeros(v.shape[:2], np.float32)
        for x0, y0, x1, y1 in boxes:
            m[y0:y1, x0:x1] = 1
        m = cv2.GaussianBlur(m, (0, 0), 3) * m  # feather inside the box only
        return v, m

    def put(dst: np.ndarray, src: np.ndarray, m: np.ndarray) -> None:
        h, w = src.shape[:2]
        sl = dst[off[1]:off[1] + h, off[0]:off[0] + w]
        sl[:] = (sl * (1 - m[..., None]) + src * m[..., None]).astype(np.uint8)

    blink = region("blink", faces.EYES)
    mouth_src = {"B": "mouth_B", "C": "mouth_C", "D": "mouth_D", "E": "mouth_E2", "G": "mouth_B", "H": "mouth_C"}
    mouths = {k: region(v, faces.MOUTH) for k, v in mouth_src.items()}
    # A (lips pressed): the rest mouth line squashed flat; F (oo): the "oh" narrowed
    mouths["A"] = _squash(base, off, faces.MOUTH, 0.35, 1.0)
    mouths["F"] = _squash(np.asarray(_compose(base, off, mouths["E"], put)), off, faces.MOUTH, 1.0, 0.62)
    heads = {}
    for who, poly in (("ada", ADA.head_poly_concept), ("bram", BRAM.head_poly_concept)):
        amask = _head_alpha(big, [((x - HEAD_BOX[0]) * 3, y * 3) for x, y in poly])
        for eyes in ("open", "blink"):
            for mk in "XABCDEFGH":
                img = base.copy()
                if eyes == "blink":
                    put(img, *blink)
                if mk != "X":
                    put(img, *mouths[mk])
                heads[(who, eyes, mk)] = np.dstack([img, amask])
    return heads


def _compose(base, off, reg, put):
    img = base.copy()
    put(img, *reg)
    return img


def _squash(img: np.ndarray, off, boxes, sy: float, sx: float) -> tuple[np.ndarray, np.ndarray]:
    """A mouth region scaled about its own centre (skin fills the gap), returned in faces_base space."""
    h, w = 240 * 3, 544 * 3
    src = img[off[1]:off[1] + h, off[0]:off[0] + w].copy()
    out = src.copy()
    m = np.zeros((h, w), np.float32)
    for x0, y0, x1, y1 in boxes:
        patch = src[y0:y1, x0:x1]
        skin = np.median(patch[[0, -1]].reshape(-1, 3), axis=0)
        cx, cy = (x1 - x0) / 2, (y1 - y0) / 2
        M = np.float32([[sx, 0, cx * (1 - sx)], [0, sy, cy * (1 - sy)]])
        warped = cv2.warpAffine(patch, M, (x1 - x0, y1 - y0), flags=cv2.INTER_LINEAR, borderMode=cv2.BORDER_CONSTANT,
                                borderValue=tuple(int(v) for v in skin))
        dark = patch.astype(int).sum(2) < 200
        base_fill = patch.copy()
        base_fill[ndimage.binary_dilation(dark, iterations=3)] = skin  # erase the old line first
        keep = warped.astype(int).sum(2) < 330
        base_fill[keep] = warped[keep]
        out[y0:y1, x0:x1] = base_fill
        m[y0:y1, x0:x1] = 1
    return out, cv2.GaussianBlur(m, (0, 0), 3) * m


def _head_alpha(big: Image.Image, poly) -> np.ndarray:
    a = np.asarray(big).astype(int)
    bg = np.abs(a - a[4, 4]).sum(2) < 40
    lab, _ = ndimage.label(bg)
    border = set(np.unique(np.concatenate([lab[0], lab[:, 0], lab[:, -1]]))) - {0}
    outside = np.isin(lab, list(border))
    pm = Image.new("L", big.size, 0)
    ImageDraw.Draw(pm).polygon(poly, fill=255)
    m = (np.asarray(pm) > 0) & ~outside
    return (ndimage.binary_erosion(m, iterations=3) * 255).astype(np.uint8)


# ---------------------------------------------------------------- the café and the table

def background(work: Path, plate: Path | None = None) -> tuple[Image.Image, np.ndarray, np.ndarray]:
    """The set's plate (the café's `bg_flat.png` unless a scene gives its own, 5:4:23a) at 2x, the old table's mask
    and the shade under it."""
    bg = Image.open(plate or work / "bg_flat.png").convert("RGB").resize((W * SS, H * SS), Image.LANCZOS)
    cx, cy = TABLE["c"]
    rx, ry = TABLE["r"]
    m = Image.new("L", (W * SS, H * SS), 0)
    d = ImageDraw.Draw(m)
    k = SS
    d.ellipse([(cx - rx) * k, (cy - ry) * k, (cx + rx) * k, (cy + ry) * k], fill=255)
    d.ellipse([(cx - rx) * k, (cy - ry + TABLE["rim"]) * k, (cx + rx) * k, (cy + ry + TABLE["rim"]) * k], fill=255)
    d.rectangle([(cx - rx) * k, cy * k, (cx + rx) * k, (cy + TABLE["rim"]) * k], fill=255)
    d.rectangle([(cx - 18) * k, cy * k, (cx + 18) * k, H * k], fill=255)  # pedestal
    # shade under the table top: everything below its rim, softly falling off toward the frame bottom
    yy, xx = np.mgrid[0:H * k, 0:W * k].astype(np.float32) / k
    inside = np.clip(1 - ((xx - cx) / rx) ** 2, 0, None)
    rim_y = cy + ry * np.sqrt(inside) + TABLE["rim"]
    sh = ((yy > rim_y - 2) & (inside > 0)).astype(np.float32)
    sh = cv2.GaussianBlur(sh, (0, 0), 8 * k)
    under = 1 - 0.42 * sh
    return bg, np.asarray(m.filter(ImageFilter.GaussianBlur(1))).astype(np.float32) / 255, under


# ---------------------------------------------------------------- performance

def stresses(wav: Path, start: float) -> list[float]:
    """Times of stressed syllables: peaks of the smoothed loudness that stand well above the line's median."""
    with wave.open(str(wav)) as w:
        sr = w.getframerate()
        x = np.frombuffer(w.readframes(w.getnframes()), np.int16).astype(np.float32)
    hop = sr // 100
    env = np.sqrt(np.convolve(x ** 2, np.ones(hop * 4) / (hop * 4), "same"))[::hop]
    env = ndimage.gaussian_filter1d(env, 4)
    pk = [i for i in range(1, len(env) - 1) if env[i] >= env[i - 1] and env[i] > env[i + 1]
          and env[i] > 1.6 * np.median(env[env > env.max() * 0.05])]
    out = []
    for i in pk:
        if not out or i / 100 - out[-1] > 0.32:
            out.append(i / 100)
    return [start + t for t in out]


def pulse(t: float, times: list[float], width: float = 0.28) -> float:
    """A quick dip and settle after each stress (anticipation-free; 0..1)."""
    v = 0.0
    for s in times:
        u = (t - s + 0.06) / width
        if 0 <= u <= 1:
            v = max(v, math.sin(math.pi * u) * (1 - 0.4 * u))
    return v


# pose schedules: (time the new pose is fully in, pose); each change takes SWAP seconds of in-between before it
SWAP = 0.2
SCHED = {
    "ada": [(0.0, "rest"), (1.75, "raise"), (4.55, "rest"), (7.0, "hold"), (10.0, "hold")],
    "bram": [(0.0, "rest"), (1.65, "hold"), (2.15, "sip"), (3.75, "hold"), (4.15, "rest"), (7.05, "raise"), (8.85, "rest"),
             (10.0, "rest")],
}


def pose_at(name: str, t: float) -> tuple[str, str, float]:
    """(from pose, to pose, mix 0..1 eased)."""
    s = SCHED[name]
    for (t0, p0), (t1, p1) in itertools.pairwise(s):
        if t < t1 - SWAP:
            return p0, p0, 0.0
        if t < t1:
            return p0, p1, ease((t - (t1 - SWAP)) / SWAP)
    return s[-1][1], s[-1][1], 0.0


def morph(a: np.ndarray, b: np.ndarray, u: float, flows) -> np.ndarray:
    """An in-between of two RGBA drawings: both warped part way along their optical flow, then mixed."""
    if u <= 0:
        return a
    if u >= 1:
        return b
    fab, fba = flows
    h, w = a.shape[:2]
    gx, gy = np.meshgrid(np.arange(w, dtype=np.float32), np.arange(h, dtype=np.float32))

    def pm(x):  # premultiplied, so nothing hidden under zero alpha (the green table) bleeds in
        y = x.astype(np.float32)
        y[..., :3] *= y[..., 3:] / 255
        return y

    wa = cv2.remap(pm(a), gx - u * fba[..., 0], gy - u * fba[..., 1], cv2.INTER_LINEAR)
    wb = cv2.remap(pm(b), gx - (1 - u) * fab[..., 0], gy - (1 - u) * fab[..., 1], cv2.INTER_LINEAR)
    k = ease(min(1, max(0, (u - 0.42) / 0.16)))  # each drawing carries the motion, cut over in the middle
    o = wa * (1 - k) + wb * k
    al = np.maximum(o[..., 3:], 1e-3)
    o[..., :3] = o[..., :3] * 255 / al
    return np.clip(o, 0, 255).astype(np.uint8)


def flow_pair(a: np.ndarray, b: np.ndarray):
    dis = cv2.DISOpticalFlow_create(cv2.DISOPTICAL_FLOW_PRESET_MEDIUM)
    ga = cv2.cvtColor(np.ascontiguousarray(a[..., :3]), cv2.COLOR_RGB2GRAY)
    gb = cv2.cvtColor(np.ascontiguousarray(b[..., :3]), cv2.COLOR_RGB2GRAY)
    ga[a[..., 3] == 0] = 255
    gb[b[..., 3] == 0] = 255
    return dis.calc(ga, gb, None), dis.calc(gb, ga, None)


# ---------------------------------------------------------------- compositing

def to_screen(layer: np.ndarray, cfg: CharCfg, m_b: tuple, dx: float, dy: float, deg: float, pivot) -> Image.Image:
    """Place an NB-px layer on the 2x canvas: scale, put the band at `band_to`, then rotate about `pivot` (screen)."""
    s = cfg.scale * SS
    m, b = m_b
    ty = cfg.band_to * SS - (m * cfg.x_at[0] + b) * s
    tx = cfg.x_at[1] * SS - cfg.x_at[0] * s
    M = np.float32([[s, 0, tx + dx * SS], [0, s, ty + dy * SS]])
    if deg:
        R = cv2.getRotationMatrix2D((pivot[0] * SS, pivot[1] * SS), deg, 1.0)
        M = (np.vstack([R, [0, 0, 1]]) @ np.vstack([M, [0, 0, 1]]))[:2].astype(np.float32)
    out = cv2.warpAffine(layer, M, (W * SS, H * SS), flags=cv2.INTER_AREA if s < 1 else cv2.INTER_LINEAR,
                         borderMode=cv2.BORDER_CONSTANT, borderValue=(0, 0, 0, 0))
    return Image.fromarray(out, "RGBA")


def rim(layer: Image.Image, strength: float = 0.32, color=None, source=None, solid=None) -> Image.Image:
    """A warm tint just inside the silhouette on the side facing the candle; a scene may give its own light colour
    and the screen point it comes from (5:4:23a). `solid` is another layer of the same figure (the body for what
    rests on the table, and the reverse): the silhouette is that of both together, so the cut between them along
    the table's top is no edge and gets no light line across a held mug (13:3:3b)."""
    full = np.asarray(layer)
    al8 = full[..., 3]
    if solid is not None:
        al8 = np.maximum(al8, np.asarray(solid)[..., 3])
    if not full[..., 3].any():
        return layer
    # 13:4:2c: the tint only falls inside the silhouette, so it is worked out on the silhouette's box plus a margin
    # wider than the blur's reach (sigma 6: 24 px, +1 for the gradient) instead of the whole 2x canvas; the pixels
    # are the same, at about a quarter of the cost of every frame.
    rows, cols = np.nonzero(al8.any(1))[0], np.nonzero(al8.any(0))[0]
    h, w = al8.shape
    m = RIM_MARGIN
    y0, y1 = max(rows[0] - m, 0), min(rows[-1] + m + 1, h)
    x0, x1 = max(cols[0] - m, 0), min(cols[-1] + m + 1, w)
    a = full[y0:y1, x0:x1].astype(np.float32)
    al = al8[y0:y1, x0:x1].astype(np.float32) / 255
    inner = ndimage.distance_transform_edt(al > 0.5)
    band = np.clip(1 - (inner - 5) / 9, 0, 1) * (inner > 4)
    gy, gx = np.gradient(cv2.GaussianBlur(al, (0, 0), 6))
    cx, cy = (source or CANDLE)[0] * SS, (source or CANDLE)[1] * SS
    yy, xx = np.mgrid[y0:y1, x0:x1]
    dxv, dyv = cx - xx, cy - yy
    n = np.hypot(dxv, dyv) + 1e-3
    gn = np.hypot(gx, gy) + 1e-6
    facing = np.clip(-(gx * dxv + gy * dyv) / (gn * n), 0, 1)
    k = (band * facing * strength)[..., None]
    a[..., :3] = a[..., :3] * (1 - k) + (WARM if color is None else np.array(color, float)) * k
    out = full.copy()
    out[y0:y1, x0:x1] = a.astype(np.uint8)
    return Image.fromarray(out, "RGBA")


RIM_MARGIN = 32  # px of canvas around the silhouette's box in `rim` (more than the blur's 25 px reach)


def contact_shadow(front: Image.Image, table: np.ndarray) -> np.ndarray:
    """Multiply factor for the table under what rests on it: a soft offset shadow, only on the table."""
    a = np.asarray(front)[..., 3].astype(np.float32) / 255
    sh = np.roll(a, (10, -4 * SS // 2), axis=(0, 1))
    sh = cv2.GaussianBlur(sh, (0, 0), 7)
    return 1 - 0.32 * np.clip(sh, 0, 1) * table


@dataclass
class Rig:
    cfg: CharCfg
    poses: dict
    lines: dict  # pose -> band line
    flows: dict


def make_rig(work: Path, cfg: CharCfg) -> Rig:
    poses = build_poses(work, cfg)
    lines = {}
    for p, fname in cfg.poses.items():
        img = np.asarray(Image.open(work / f"{fname}.png").convert("RGB"))
        if p != "rest":
            img = _align(np.asarray(Image.open(work / f"{cfg.poses['rest']}.png").convert("RGB")), img, 1000)
        lines[p] = _band_line(*_alpha(img))
    return Rig(cfg, poses, lines, {})


def layer_mix(rig: Rig, kind: str, p0: str, p1: str, u: float) -> np.ndarray:
    a, b = getattr(rig.poses[p0], kind), getattr(rig.poses[p1], kind)
    if p0 == p1 or u <= 0:
        return a
    if u >= 1:
        return b
    key = (kind, p0, p1)
    if key not in rig.flows:
        sa = cv2.resize(a, None, fx=0.5, fy=0.5, interpolation=cv2.INTER_AREA)
        sb = cv2.resize(b, None, fx=0.5, fy=0.5, interpolation=cv2.INTER_AREA)
        fab, fba = flow_pair(sa, sb)
        up = lambda f: cv2.resize(f, (a.shape[1], a.shape[0])) * 2
        rig.flows[key] = (up(fab), up(fba))
    return morph(a, b, u, rig.flows[key])


@dataclass
class Act:
    speech: list
    stress: list
    blinks: list
    lean: list
    look_tilt: list


def acting(audio: Path, speech: Path) -> dict[str, Act]:
    ada_c = json.loads((speech / "ada_line3_joy06_amazement03.json").read_text())
    bram_c = json.loads((speech / "bram_line1_joy05.json").read_text())
    ada_bil = [0.06, 0.51, 1.27, 1.59, 1.71, 3.00, 3.43, 3.60, 3.83, 4.16]
    bram_bil = [0.02, 1.17, 1.30, 1.56, 1.94, 2.40]
    return {
        "ada": Act(visemes(ada_c, ada_bil, A0), stresses(audio / "ada_line3.wav", A0), [0.3, 2.95, 5.9, 7.2, 9.3],
                   [(0, 0.0), (1.4, 0.0), (1.75, 1.8), (4.4, 1.5), (4.9, 0.0), (6.6, 0.0), (7.1, 1.2), (10, 1.0)],
                   [(0, -1.0), (A0 + 0.9, 1.5), (A0 + 2.3, -1.0), (A0 + 3.4, 2.0), (A0 + 4.6, -1.5), (B0 + 0.4, -3.0),
                    (B0 + 1.9, -1.5), (B0 + 3.0, -3.5), (10, -3.0)]),
        "bram": Act(visemes(bram_c, bram_bil, B0), stresses(audio / "bram_line1.wav", B0), [1.0, 4.4, 5.6, B0 + 1.3, 9.6],
                    [(0, 0.0), (1.45, 0.0), (1.85, 1.6), (2.1, -2.2), (3.7, -2.0), (4.2, 0.0), (6.8, 0.0), (7.05, -1.5),
                     (8.8, -1.0), (9.2, 0.0), (10, 0.0)],
                    [(0, 2.0), (1.6, 2.5), (1.9, 4.5), (2.15, -2.5), (3.7, -2.0), (4.2, 2.5), (A0 + 4.5, 3.0), (B0, 1.5),
                     (B0 + 0.8, -1.0), (B0 + 1.7, 2.0), (B0 + 2.6, -0.5), (10, 1.5)]),
    }


def frame(t: float, bg: Image.Image, table: np.ndarray, under: np.ndarray, rigs: dict, heads: dict, acts: dict) -> Image.Image:
    laps, bodies, fronts, overs, head_ims = [], [], [], [], []
    for name, rig in rigs.items():
        cfg, act = rig.cfg, acts[name]
        p0, p1, u = pose_at(name, t)
        speaking = sample(act.speech, t, None) is not None
        bob = pulse(t, act.stress) if speaking else 0.0
        breathe = math.sin(2 * math.pi * 0.25 * t + (0 if name == "ada" else 1.9))
        lean = track(act.lean, t) * (1 if name == "ada" else -1)
        dy = 2.2 * bob + 0.9 * breathe
        line = rig.lines[p1 if u >= 0.5 else p0]
        piv = (cfg.x_at[1], cfg.band_to)
        body = layer_mix(rig, "body", p0, p1, u)
        laps.append(to_screen(rig.poses[p1 if u >= 0.5 else p0].lap, cfg, line, 0, dy, -lean, piv))
        bodies.append(rim(to_screen(body, cfg, line, 0, dy, -lean, piv)))
        fronts.append(to_screen(layer_mix(rig, "front", p0, p1, u), cfg, line, 0, dy, -lean, piv))
        cur = p1 if u >= 0.5 else p0
        if rig.poses[cur].over_head is not None:
            overs.append(to_screen(rig.poses[cur].over_head, cfg, line, 0, dy, -lean, piv))
        # head: concept 7 art at the body's own scale (concept px -> NB px is 4.45)
        eyes = "blink" if blink_amount(t, act.blinks) > 0.5 or (name == "bram" and cur == "sip") else "open"
        mouth = sample(act.speech, t, "X")
        sipw = (u if p1 == "sip" else 0.0) + ((1 - u) if p0 == "sip" else 0.0)
        if name == "bram" and cur == "sip":
            mouth = "A"
        h = heads[(name, eyes, mouth)]
        k = 4.45 / 3  # head canvas is 3x concept
        cx = (cfg.concept_chin[0] - HEAD_BOX[0]) * 3
        cy = cfg.concept_chin[1] * 3
        tilt = track(act.look_tilt, t) + 2.5 * bob * (1 if name == "ada" else -1) - 5.0 * sipw
        nod = 3.0 * bob
        hx = -60.0 * sipw  # Bram's head meets the mug
        M = np.float32([[k, 0, cfg.nb_chin[0] - cx * k + hx], [0, k, cfg.nb_chin[1] - cy * k + nod / cfg.scale + 12 * sipw]])
        R = cv2.getRotationMatrix2D(cfg.nb_chin, tilt, 1.0)
        M = (np.vstack([R, [0, 0, 1]]) @ np.vstack([M, [0, 0, 1]]))[:2].astype(np.float32)
        hl = cv2.warpAffine(h, M, (body.shape[1], body.shape[0]), flags=cv2.INTER_AREA, borderValue=(0, 0, 0, 0))
        head_ims.append(rim(to_screen(hl, cfg, line, 0, dy, -lean, piv)))
    cv = bg.copy().convert("RGBA")
    for lp in laps:
        cv.alpha_composite(lp)
    # shade under the table top, then the table itself from the café art, with contact shadows under what rests on it
    c = np.asarray(cv).astype(np.float32)
    c[..., :3] *= under[..., None]
    cv = Image.fromarray(c.astype(np.uint8), "RGBA")
    bga = np.asarray(bg).astype(np.float32)
    shade = np.ones(table.shape, np.float32)
    for f in fronts:
        shade *= contact_shadow(f, table)
    tab = np.dstack([bga * shade[..., None], table * 255]).astype(np.uint8)
    cv.alpha_composite(Image.fromarray(tab, "RGBA"))
    for b in bodies:
        cv.alpha_composite(b)
    for f in fronts:
        cv.alpha_composite(rim(f, 0.22))
    for hl in head_ims:
        cv.alpha_composite(hl)
    for o in overs:
        cv.alpha_composite(o)
    return cv.resize((W, H), Image.LANCZOS).convert("RGB")


def render(work: Path, audio: Path, speech: Path, frames: tuple[int, int] | None = None, still: float | None = None) -> Path:
    out = work / "take2"
    fdir = out / "frames"
    fdir.mkdir(parents=True, exist_ok=True)
    bg, table, under = background(work)
    rigs = {"ada": make_rig(work, ADA), "bram": make_rig(work, BRAM)}
    heads = build_heads(work)
    acts = acting(audio, speech)
    if still is not None:
        p = out / f"still_{still:.2f}.png"
        frame(still, bg, table, under, rigs, heads, acts).save(p)
        return p
    n = int(DURATION * FPS)
    a, b = frames or (0, n)
    for i in range(a, b):
        frame(i / FPS, bg, table, under, rigs, heads, acts).save(fdir / f"{i:04d}.png")
    if frames:
        return fdir
    wav = dialogue_mix(audio, out / "dialogue.wav")
    mp4 = out / "flat2d_cafe_shot_v2.mp4"
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-framerate", str(FPS), "-i", str(fdir / "%04d.png"), "-i", str(wav),
                    "-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20", "-preset", "slow", "-c:a", "aac", "-b:a", "128k",
                    "-movflags", "+faststart", "-shortest", str(mp4)], check=True)
    return mp4


def dialogue_mix(audio: Path, wav: Path) -> Path:
    """Ada's line at A0 and Bram's at B0, mixed to ten seconds of 48 kHz mono."""
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(audio / "ada_line3.wav"), "-i", str(audio / "bram_line1.wav"),
                    "-filter_complex", (f"[0]adelay={int(A0 * 1000)}|{int(A0 * 1000)}[a];[1]adelay={int(B0 * 1000)}|{int(B0 * 1000)}[b];"
                    "[a][b]amix=inputs=2:normalize=0,apad,atrim=0:10[o]"), "-map", "[o]", "-ar", "48000", "-ac", "1", str(wav)], check=True)
    return wav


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


def three_way(work: Path, current_sbs: Path, v2: Path, dest: Path) -> Path:
    """Concept 7 still | current 3D (the left half of the take-1 side-by-side) | flat 2D v2, 640x360 each, v2's sound."""
    from PIL import ImageFont

    pw, ph = 640, 360
    try:
        font = ImageFont.truetype("/System/Library/Fonts/Supplemental/Arial Bold.ttf", 22)
    except OSError:
        font = ImageFont.load_default()

    def label(im: Image.Image, text: str) -> Image.Image:
        d = ImageDraw.Draw(im)
        _x0, _y0, x1, y1 = d.textbbox((12, 10), text, font=font)
        d.rectangle([0, 0, x1 + 12, y1 + 10], fill=(28, 24, 22, 230))
        d.text((12, 10), text, font=font, fill=(245, 240, 232, 255))
        return im

    tmp = dest.parent / "three_way_parts"
    tmp.mkdir(parents=True, exist_ok=True)
    c = Image.open(work / "in/concept/flat2d_s23.png").convert("RGB")
    c = c.resize((round(c.width * ph / c.height), ph), Image.LANCZOS)
    panel = Image.new("RGBA", (pw, ph), (236, 233, 226, 255))
    panel.paste(c, ((pw - c.width) // 2, 0))
    label(panel, "Concept 7 (still)").convert("RGB").save(tmp / "concept.png")
    for name, text in (("l3d", "Current 3D (takes 0085 + 0084)"), ("l2d", "Flat 2D v2")):
        label(Image.new("RGBA", (pw, ph), (0, 0, 0, 0)), text).save(tmp / f"{name}.png")
    fc = (f"[1:v]crop=960:540:0:0,scale={pw}:{ph},setsar=1[a];[2:v]scale={pw}:{ph},setsar=1[b];"
          f"[a][3:v]overlay=0:0[a2];[b][4:v]overlay=0:0[b2];[0:v][a2][b2]hstack=inputs=3[v]")
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-loop", "1", "-framerate", str(FPS), "-i", str(tmp / "concept.png"),
                    "-i", str(current_sbs), "-i", str(v2), "-i", str(tmp / "l3d.png"), "-i", str(tmp / "l2d.png"),
                    "-filter_complex", fc, "-map", "[v]", "-map", "2:a", "-t", str(DURATION), "-c:v", "libx264", "-pix_fmt",
                    "yuv420p", "-crf", "23", "-preset", "slow", "-c:a", "aac", "-b:a", "128k", "-movflags", "+faststart",
                    str(dest)], check=True)
    return dest
