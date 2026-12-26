"""Implements 13:3:1d, 13:3:1e, 13:3:1f — automatic measuring of a kit's drawings, and the checks that reject a broken kit.

Every coordinate is in the base drawing's own pixels (`rest.png`), the same convention as the built-in rigs'
`CharCfg` and `take3.FEATURES` (5:4:20a, 5:4:20b).
"""

from __future__ import annotations

import json
from pathlib import Path

import cv2
import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage

from ..styletest import take2 as T

POSES = ("rest", "raise", "hold", "sip", "mid", "mid_sip")
REQUIRED = ("rest", "hold")


class KitRejected(RuntimeError):
    """The drawings cannot make a working kit; the job is rejected with this reason."""


def load_rgb(p: Path, size: tuple[int, int] | None = None) -> np.ndarray:
    im = Image.open(p).convert("RGB")
    if size and im.size != size:
        im = im.resize(size, Image.LANCZOS)
    return np.asarray(im)


def shift_between(ref: np.ndarray, img: np.ndarray, rows: slice) -> tuple[float, float, float]:
    """(dx, dy, response) moving `img` onto `ref`, by phase correlation over `rows`."""
    g0 = cv2.cvtColor(ref[rows], cv2.COLOR_RGB2GRAY).astype(np.float32)
    g1 = cv2.cvtColor(img[rows], cv2.COLOR_RGB2GRAY).astype(np.float32)
    (dx, dy), resp = cv2.phaseCorrelate(g0, g1)
    return dx, dy, resp


def translate(img: np.ndarray, dx: float, dy: float, nearest: bool = True) -> np.ndarray:
    M = np.float32([[1, 0, -dx], [0, 1, -dy]])
    return cv2.warpAffine(img, M, (img.shape[1], img.shape[0]), flags=cv2.INTER_NEAREST if nearest else cv2.INTER_LINEAR,
                          borderValue=tuple(int(v) for v in img[6, 6]))


def seg_masks(seg: np.ndarray) -> dict[str, np.ndarray]:
    """Colour-coded regions of the segmentation edit."""
    a = seg.astype(int)
    r, g, b = a[..., 0], a[..., 1], a[..., 2]
    return {
        "magenta": (r > 190) & (g < 90) & (b > 190),
        "cyan": (r < 90) & (g > 190) & (b > 190),
        "blue": (r < 80) & (g < 80) & (b > 170),
        "red": (r > 190) & (g < 70) & (b < 70),
    }


def components(m: np.ndarray, n: int, min_px: int) -> list[tuple[int, int, int, int, int]]:
    """Up to `n` largest components as (area, x0, y0, x1, y1), left to right."""
    lab, k = ndimage.label(m)
    if not k:
        return []
    areas = np.bincount(lab.ravel())[1:]
    order = np.argsort(areas)[::-1][:n]
    out = []
    for i in order:
        if areas[i] < min_px:
            continue
        ys, xs = np.nonzero(lab == i + 1)
        out.append((int(areas[i]), int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1))
    return sorted(out, key=lambda c: c[1])


def pad(box, p: int, w: int, h: int) -> list[int]:
    x0, y0, x1, y1 = box
    return [max(0, x0 - p), max(0, y0 - p), min(w, x1 + p), min(h, y1 + p)]


def eye_ok(rest: np.ndarray, box) -> bool:
    """A white region with a dark pupil inside it, as `take3.build_head` needs."""
    x0, y0, x1, y1 = box
    patch = rest[y0:y1, x0:x1].astype(int)
    white = patch.min(2) > 205
    dark = patch.sum(2) < 260
    if white.sum() < 30:
        return False
    pts = np.argwhere(white)[:, ::-1].astype(np.int32)
    hull = np.zeros(white.shape, np.uint8)
    cv2.fillConvexPoly(hull, cv2.convexHull(pts), 1)
    hull = ndimage.binary_erosion(hull, iterations=2)
    return int((hull & dark).sum()) >= 12


def skin_point(rest: np.ndarray, head: np.ndarray, avoid: np.ndarray, between: tuple[int, int], xs: tuple[int, int]) -> list[int]:
    """A flat skin spot: the 7x7 window of lowest spread, of the face's most common light colour, between the eyes'
    bottom and the mouth's top."""
    y0, y1 = between
    x0, x1 = xs
    best, best_score = None, 1e9
    region = rest[y0:y1, x0:x1].reshape(-1, 3).astype(int)
    light = region[region.sum(1) > 300]
    if len(light) == 0:
        light = region
    q = (light // 12) * 12
    keys, cnt = np.unique(q, axis=0, return_counts=True)
    mode = keys[cnt.argmax()] + 6
    for y in range(y0 + 4, y1 - 4, 4):
        for x in range(x0 + 4, x1 - 4, 4):
            if not head[y, x] or avoid[y - 4:y + 5, x - 4:x + 5].any():
                continue
            w = rest[y - 3:y + 4, x - 3:x + 4].reshape(-1, 3).astype(int)
            score = w.std(0).sum() + np.abs(w.mean(0) - mode).sum()
            if score < best_score:
                best, best_score = [x, y], score
    if best is None:
        raise KitRejected("no flat skin area found on the face")
    return best


def head_mask(m: dict[str, np.ndarray], h: int) -> np.ndarray | None:
    """The head: the largest group of segmentation regions, joined across thin gaps (a glasses frame's dark lines
    can cut the magenta into a crown and a face), closed and filled."""
    raw = m["magenta"] | m["cyan"] | m["blue"] | m["red"]
    gap = max(4, round(0.008 * h))
    lab, k = ndimage.label(ndimage.binary_dilation(raw, iterations=gap))
    if not k:
        return None
    group = lab == (np.argmax(np.bincount(lab.ravel())[1:]) + 1)
    pad_ = gap + 2
    head = np.pad(raw & group, pad_)
    head = ndimage.binary_closing(head, iterations=gap)[pad_:-pad_, pad_:-pad_]
    return ndimage.binary_fill_holes(head)


def below_band(char: np.ndarray, green: np.ndarray) -> float:
    """Share of the character's pixels lower than the green band's lowest row: a seated figure is hidden by it."""
    rows = np.nonzero(green.any(1))[0]
    total = int(char.sum())
    if not total:
        return 0.0
    return float(char[rows.max() + 1:].sum()) / total


def head_polygon(head: np.ndarray) -> list[list[int]]:
    cs, _ = cv2.findContours(head.astype(np.uint8), cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    c = max(cs, key=cv2.contourArea)
    c = cv2.approxPolyDP(c, 5.0, True)
    return [[int(p[0][0]), int(p[0][1])] for p in c]


def sip_front(rest: np.ndarray, sip: np.ndarray, head: np.ndarray, eyes: list | None = None
              ) -> list[list[int]] | None:
    """Polygon of the sip's hand and mug over the head: the largest region near the head where the aligned sip
    drawing differs from the base. The eyes are left out (13:3:1e): a sip drawn with half-shut, shaded eyes would
    otherwise join the mug's region and its eye be drawn over the face as a dark smudge (jelly-stella)."""
    char, _ = T._alpha(sip)
    diff = (np.abs(sip.astype(int) - rest.astype(int)).sum(2) > 90) & char
    for x0, y0, x1, y1 in eyes or []:
        diff[max(0, y0 - 24):y1 + 24, max(0, x0 - 24):x1 + 24] = False
    near = ndimage.binary_dilation(head, iterations=160)
    ys = np.nonzero(head.any(1))[0]
    near[ys.max() + 260:] = False
    m = ndimage.binary_opening(diff & near, iterations=2)
    m = ndimage.binary_closing(m, iterations=6)
    lab, k = ndimage.label(m)
    if not k:
        return None
    areas = np.bincount(lab.ravel())[1:]
    big = int(np.argmax(areas)) + 1
    if areas[big - 1] < 0.04 * head.sum():
        return None
    pts = np.argwhere(lab == big)[:, ::-1].astype(np.int32)
    hull = cv2.convexHull(pts)
    return [[int(p[0][0]), int(p[0][1])] for p in cv2.approxPolyDP(hull, 4.0, True)]


def brows_above_eyes(brows: list, eyes: list) -> list[list[int]]:
    """The brow boxes that are brows (13:3:1e): a blue mark centred inside an eye (a pupil highlight, a monocle's
    rim) is dropped, so no piece of the pupil is cut out and lifted as a brow; a brow box reaching into the eye below
    it is cut off at the eye's top, so the eye's outline does not lift with it. A character may have no brows."""
    out = []
    for x0, y0, x1, y1 in brows:
        under = [e for e in eyes if min(x1, e[2]) > max(x0, e[0])]
        if any((y0 + y1) / 2 >= e[1] for e in under):
            continue
        if under:
            y1 = min(y1, min(e[1] for e in under) - 2)
        if y1 - y0 >= 6:
            out.append([x0, y0, x1, y1])
    return out


HAIR_W = 0.45  # a red region wider than this share of the head is facial hair painted as the mouth (13:3:1d)


def find_mouth(red: np.ndarray, head: np.ndarray, min_px: int, drawing: np.ndarray | None = None,
               eyes: list | None = None) -> tuple[list[int], tuple[int, int, int, int], list]:
    """(centre, box, outline polygon) of the mouth among the segmentation's red regions (13:3:1d). The segmentation
    edit often paints a moustache red as well: a region wider than `HAIR_W` of the head is a moustache across the
    face, and of the rest the lowest is the mouth (a moustache sits above it), joined with any piece level with it.
    It may also paint the skin beside the drawn mouth instead of the mouth line: dark strokes of the base drawing
    touching or near the red region and no larger than it (never a moustache or beard, which is much larger) are the
    mouth, and the polygon is drawn round them. Where only facial hair is red, the mouth goes just below it at its
    middle and erases nothing (empty polygon), so the hair is never painted out by a mouth swap. Nothing inside the
    `eyes` boxes is ever the mouth (a red wash over the lower eyes once took both pupils into spirit-ember's)."""
    eye_m = np.zeros(red.shape, bool)
    for x0, y0, x1, y1 in eyes or []:
        eye_m[y0:y1, x0:x1] = True
    red = red & ~eye_m
    lab, k = ndimage.label(red)
    hw = max(1, int(head.any(0).sum()))
    regs = []
    for i in range(1, k + 1):
        ys, xs = np.nonzero(lab == i)
        if len(ys) >= min_px:
            regs.append((i, int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1))
    if not regs:
        raise KitRejected("the mouth was not found")
    hair = [r for r in regs if (r[3] - r[1]) > HAIR_W * hw]
    rest = [r for r in regs if r not in hair]
    if not rest:
        _, x0, y0, x1, y1 = max(hair, key=lambda r: (r[3] - r[1]) * (r[4] - r[2]))
        cx = (x0 + x1) // 2
        col = np.nonzero((lab > 0)[:, max(0, cx - 20):cx + 20].any(1))[0]
        yb = int(col.max()) if len(col) else y1
        gap = max(16, (y1 - y0) // 4)
        return [cx, yb + gap], (cx - 4, yb + gap - 4, cx + 4, yb + gap + 4), []
    low = max(rest, key=lambda r: r[4])
    pick = [r for r in rest if r[4] > low[2] and r[2] < low[4]]  # pieces level with the lowest
    mask = np.isin(lab, [r[0] for r in pick])
    if drawing is not None:
        dark = (drawing.astype(int).sum(2) < 300) & ~eye_m
        near = ndimage.binary_dilation(mask, iterations=max(8, int(0.012 * drawing.shape[0])))
        dl, dn = ndimage.label(dark & ndimage.binary_dilation(near, iterations=60))
        strokes = np.zeros_like(mask)
        for j in range(1, dn + 1):
            c = dl == j
            if (c & near).any() and c.sum() <= 1.5 * mask.sum():
                strokes |= c
        if strokes.any():
            mask = strokes  # the drawn mouth line (or the outline round an open mouth)
    ys, xs = np.nonzero(mask)
    x0, y0, x1, y1 = int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1
    grown = ndimage.binary_dilation(mask, iterations=6).astype(np.uint8)
    cs, _ = cv2.findContours(grown, cv2.RETR_EXTERNAL, cv2.CHAIN_APPROX_NONE)
    c = cs[0] if len(cs) == 1 else cv2.convexHull(np.vstack(cs))  # the mouth's own outline; pieces joined by a hull
    poly = [[int(p[0][0]), int(p[0][1])] for p in cv2.approxPolyDP(c, 2.0, True)]
    return [(x0 + x1) // 2, (y0 + y1) // 2], (x0, y0, x1, y1), poly


ONE_SHAPE = 0.35  # share of the head's edge against the background under which the head is a face set in its body
OUTLINE_REACH = 0.02  # of the drawing's height: past the thickest drawn outline (0.9%, 13:3:2d) and a little gap
BELOW_MOUTH = 0.025  # of the drawing's height: where a one-shape character's head is cut, under the mouth (13:3:1f)


def outer_share(head: np.ndarray, char: np.ndarray) -> float:
    """How much of the head's edge lies against the background rather than inside the figure."""
    edge = head & ~ndimage.binary_erosion(head, iterations=2)
    if not edge.any():
        return 1.0
    # the segmentation paints inside the drawn outline, so an edge within the outline's width or so of the
    # background is against it
    near = ndimage.distance_transform_edt(char) < OUTLINE_REACH * head.shape[0]
    return float((edge & near).sum()) / float(edge.sum())


def whole_top(head: np.ndarray, char: np.ndarray, mouth_y1: int) -> np.ndarray:
    """Implements 13:3:1f: the head the rig turns is the top of the body down to just below the mouth (13:3:2b). On a
    one-shape character (head and body one drawing, no neck) the segmentation can paint only the face; turning that
    face alone slid it inside a still body, with the drawing's outline and shading broken around it, so the head is
    then the whole figure above a cut just under the mouth (and the face, wherever it reaches lower)."""
    if outer_share(head, char) >= ONE_SHAPE:
        return head
    h = head.shape[0]
    y_cut = min(int(mouth_y1 + BELOW_MOUTH * h), int(np.nonzero(head.any(1))[0].max()))
    top = char.copy()
    top[y_cut:] = False
    lab, _ = ndimage.label(top)
    ids = set(np.unique(lab[head])) - {0}  # the figure's pieces the face lies in (lab is 0 below the cut)
    return head | np.isin(lab, list(ids))


def recut(kit: dict, rest: np.ndarray) -> dict:
    """A kit measured before 13:3:1f with its head cut redrawn by `whole_top` from its base drawing; sizes, chin and
    features unchanged, so it is drawn where and as large as before."""
    char, _ = T._alpha(rest)
    hm = Image.new("L", (rest.shape[1], rest.shape[0]), 0)
    ImageDraw.Draw(hm).polygon([tuple(p) for p in kit["head_cut"]], fill=255)
    head = np.asarray(hm) > 0
    new = whole_top(head, char, int(kit["features"]["mouth_erase"][3]))
    return kit if new is head else dict(kit, head_cut=head_polygon(new))


def measure(d: Path) -> dict:
    """kit.json for the drawings in `d` (rest.png, seg.png and the pose drawings present). Raises KitRejected."""
    for p in REQUIRED + ("seg",):
        if not (d / f"{p}.png").exists():
            raise KitRejected(f"missing drawing {p}")
    rest = load_rgb(d / "rest.png")
    h, w = rest.shape[:2]
    char, green = T._alpha(rest)
    if green.sum() < 0.03 * h * w:
        raise KitRejected("no green table band in the base drawing")
    try:
        band = T._band_line(char, green)
    except (TypeError, ValueError, np.linalg.LinAlgError) as e:
        raise KitRejected("the table band's edge could not be found") from e

    below = below_band(char, green)
    if below > 0.06:
        raise KitRejected(f"{below:.0%} of the character shows below the table band, so it is not seated behind it")

    seg = load_rgb(d / "seg.png", (w, h))
    lower = slice(int(h * 0.55), h)
    dx, dy, resp = shift_between(rest, seg, lower)
    if abs(dx) > 60 or abs(dy) > 60:
        raise KitRejected("the segmentation drawing moved the character")
    seg = translate(seg, dx, dy)
    m = seg_masks(seg)
    head = head_mask(m, h)
    if head is None:
        raise KitRejected("the head was not found")
    ys, xs = np.nonzero(head)
    min_feat = max(40, int(head.sum() * 0.0008))
    eyes = components(m["cyan"] & head, 2, min_feat)
    if len(eyes) != 2:
        raise KitRejected("two eyes were not found")
    eye_boxes = [pad(e[1:], 14, w, h) for e in eyes]
    for b in eye_boxes:
        if not eye_ok(rest, b):
            raise KitRejected("an eye has no white with a pupil, so it cannot look around")
    brows = components(m["blue"] & ndimage.binary_dilation(head, iterations=20), 2, min_feat // 2)
    if not brows:
        raise KitRejected("the eyebrows were not found")
    brow_boxes = brows_above_eyes([pad(b[1:], 8, w, h) for b in brows], [e[1:] for e in eyes])
    mouth, (mx0, my0, mx1, my1), mouth_poly = find_mouth(m["red"] & head, head, min_feat // 2, rest, eye_boxes)
    # The chin is the bottom of the head below the mouth, followed down without gaps, so hair hanging past the
    # chin (braids, long hair) neither moves the chin nor counts toward the head's size.
    col = head[:, max(0, mouth[0] - 20):mouth[0] + 20].any(1)
    chin_y = my1
    while chin_y + 1 < h and col[chin_y + 1]:
        chin_y += 1
    hh = chin_y - int(ys.min())
    if not (0.2 * h <= hh <= 0.6 * h):
        raise KitRejected(f"the head (crown to chin) is {hh / h:.0%} of the drawing's height, outside 20% to 60%")
    mouth_w = int(np.clip((mx1 - mx0) * 1.05, 0.1 * hh, 0.22 * hh))
    feats = np.zeros_like(head)
    for x0, y0, x1, y1 in eye_boxes + brow_boxes:
        feats[y0:y1, x0:x1] = True
    feats[my0 - 10:my1 + 10, mx0 - 10:mx1 + 10] = True
    eye_bottom = max(b[3] for b in eye_boxes)
    face_x = (min(b[0] for b in eye_boxes), max(b[2] for b in eye_boxes))
    skin = skin_point(rest, head, feats, (min(eye_bottom, my0 - 8), max(my0, eye_bottom + 16)), face_x)
    kit = {
        "version": 1,
        "facing": "right",
        "size": [w, h],
        "band": list(band),
        "head_cut": head_polygon(whole_top(head, char, my1)),  # sizes and chin from the face, the cut 13:3:1f
        "head_box": [int(xs.min()), int(ys.min()), int(xs.max()) + 1, int(ys.max()) + 1],
        "nb_chin": [mouth[0], chin_y],
        "features": {"eyes": eye_boxes, "brows": brow_boxes, "mouth_erase": pad((mx0, my0, mx1, my1), 8, w, h),
                     "mouth_poly": mouth_poly, "mouth": mouth, "mouth_w": mouth_w, "skin": skin, "lash": False},
        "poses": {"rest": "rest"},
        "sip_front": None,
        "dropped": [],
    }
    # the other drawings: aligned to the base on the head and shoulders, as `take2._align` does when rigging
    for p in POSES[1:]:
        f = d / f"{p}.png"
        if not f.exists():
            continue
        img = load_rgb(f, (w, h))
        dx, dy, resp = shift_between(rest, img, slice(0, min(1000, h)))
        if abs(dx) > 80 or abs(dy) > 80 or resp < 0.05:
            if p in REQUIRED:
                raise KitRejected(f"the {p} drawing does not line up with the base")
            kit["dropped"].append(f"{p}: does not line up")
            continue
        _, g = T._alpha(img)
        if g.sum() < 0.5 * green.sum():
            if p in REQUIRED:
                raise KitRejected(f"the {p} drawing lost the green table band")
            kit["dropped"].append(f"{p}: lost the green table band")
            continue
        if p == "sip":
            poly = sip_front(rest, translate(img, dx, dy), head, eye_boxes)
            if poly is None:
                kit["dropped"].append("sip: no hand and mug found over the head")
                continue
            kit["sip_front"] = poly
        kit["poses"][p] = p
    if "sip" not in kit["poses"]:
        kit["poses"].pop("mid_sip", None)
    if "raise" not in kit["poses"]:
        kit["poses"].pop("mid", None)
    if "hold" not in kit["poses"]:
        raise KitRejected("no hold drawing")
    return kit


def write(d: Path) -> dict:
    kit = measure(d)
    (d / "kit.json").write_text(json.dumps(kit, indent=1))
    return kit
