"""Implements 13:3:2b, 13:3:2c, 13:3:2d, 13:3:1f.

Builds the kits of the 18 default characters and their colour schemes, and the catalog the server reads.

Each kit is drawn by Nano Banana Pro edits like an uploaded design's (13:3:1d), with prompts for these round,
non-human bodies: the character's own design is the only style reference (not concept 7), its arms are short with
mitten hands, the "head" the rig moves is the top of the body that holds the face, and each eye gets a small white
around its dark pupil and a tiny brow so the rig can move gaze and brows. Paid calls are ledgered under scene
`default_cast_kits`, capped at 45 USD (first 25 USD to build all 18, then raised to finish them). Then every scheme of
13:3:2c recolours every drawing of the kit the same way, and each scheme is packed as its own kit zip with a preview.

Run: DMA_GCP_ACCOUNT=<gmail> python -m dma_studio.cast.kits SRC_DIR OUT_DIR [--only id,id] [--workers N] [--no-mids] [--dry]
     python -m dma_studio.cast.kits SRC_DIR OUT_DIR --remeasure   (no paid calls: clean, measure, fit, recolour, pack)
     python -m dma_studio.cast.kits SRC_DIR OUT_DIR --pack-only   (no paid calls: measure, recolour, pack, catalog)
     python -m dma_studio.cast.kits --recut CAST_DIR   (no paid calls: 13:3:1f head cuts in a mirror of default_cast/)
"""

from __future__ import annotations

import concurrent.futures as cf
import datetime as dt
import io
import json
import shutil
import sys
import tempfile
import threading
import tomllib
from pathlib import Path

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage

from ..kit import build as B
from ..kit import measure as M
from . import designs as D
from . import palette as P

STUDIO = Path(__file__).resolve().parents[3]
LEDGER = STUDIO / "ledger.jsonl"
SCENE = "default_cast_kits"
CAP_USD = 45.0  # Implements 13:3:2d: raised to finish all eighteen
NB_USD = B.NB_USD
_lock = threading.Lock()

STYLE = ("in exactly the same flat 2D kawaii sticker style as the first image: the same thick dark outline of one even "
         "weight, flat colours with one soft shadow tone, no gradients, no texture")
LOOK = ("Keep the character exactly as designed: the same round non-human body shape, colours, markings, accessories "
        "and outfit. Each eye is a small white oval with a big round dark pupil inside it, so a clear white rim shows "
        "around the pupil (never a solid black eye), and above each eye is a tiny short simple eyebrow stroke in the "
        "outline colour; the mouth is a small simple closed smile. They are "
        "a grown-up with a calm, relaxed demeanour")
SEAT = ("Redraw exactly the character from the first image {style}. {look}. Show them seated at a café table in a "
        "three-quarter view, body and face turned toward the right of the image, seen from the top of the head (with any "
        "ears, horns, hat or antennae) down to the table top, the character centred and about sixty percent of the image width, with "
        "plain background showing on both sides of them above the table. Their short arms come forward and rest on the table top in front of them, pointing toward the right, with simple round "
        "mitten hands, relaxed and empty. A plain cream ceramic mug, sized naturally for their hand, stands on the table "
        "just beyond their hands. The table top is one flat pure green (#00FF00) band with no outline and no shading "
        "across the bottom quarter of the image, and the image ends there: they sit, so nothing of them shows below or "
        "through the table band. Plain flat off-white background, nothing else, no shadow on the background.")
POSE = ("Keep this image exactly the same, every line, colour, the face, the body, the green table band and the "
        "background unchanged and in the same place, the same flat 2D style and outline weight. The table band stays "
        "pure green (#00FF00). Change only the short arms: {what} Hands stay simple round mittens, the mug stays the same "
        "size.")
POSES = {
    "raise": ("the arm nearer the viewer lifts off the table into an open, friendly explaining gesture at chest height, "
              "mitten turned up and toward the right; the other arm stays resting on the table."),
    "hold": "both mittens wrap warmly around the mug, which stays on the table just in front of them.",
    "sip": ("the arm nearer the viewer lifts the mug to the mouth and they sip from it, the mug tilted, eyes half closed; "
            "the other arm stays resting on the table."),
}
MID = ("Keep the first image exactly the same, every line, colour, the face, the body, the green table band and the "
       "background unchanged and in the same place, the same flat 2D style and outline weight. Change only the arm "
       "nearer the viewer: draw it exactly half way through the move from where it rests in the first image to where "
       "it is in the second image: {what} The mitten stays a simple round mitten, the mug stays the same size.")
MIDS = {
    "mid": ("rest", "raise", "the arm lifted at a forty-five degree angle off the table, the mitten turning up, still "
                             "below chest height."),
    "mid_sip": ("hold", "sip", "the mitten holding the mug, lifted half way between the table and the mouth, the mug "
                              "upright, eyes open."),
}
SEG = ("Keep this image exactly the same size, framing and position of everything. Repaint only these regions as flat "
       "solid colour fills with no outlines and no shading: the face part of the character, meaning the top of the "
       "body from its very top (with any ears, horns, hat, hair or antennae) down to a level just below the mouth, in "
       "pure magenta (#FF00FF); the whites of both eyes, with the pupils inside them, in pure cyan (#00FFFF); both "
       "eyebrows in pure blue (#0000FF); the mouth in pure red (#FF0000). Everything else, the rest of the body below the "
       "mouth, the arms, mittens, mug, the green table band and the background, stays exactly as it is.")


def spent() -> float:
    if not LEDGER.exists():
        return 0.0
    return sum(json.loads(line).get("est_usd", 0) for line in LEDGER.read_text().splitlines()
               if line.strip() and json.loads(line).get("scene") == SCENE)


def _book(name: str, est: float) -> None:
    with _lock:
        total = spent()
        if total + est > CAP_USD + 1e-9:
            raise RuntimeError(f"{name}: {est:.2f} USD would take {SCENE} to {total + est:.2f} USD, past its {CAP_USD} cap")
        with LEDGER.open("a") as f:
            f.write(json.dumps({"at": dt.datetime.now(dt.UTC).isoformat(timespec="seconds"), "cache_key": name,
                                "element": f"{SCENE}:{name}", "est_usd": est, "model": B.NB_MODEL, "provider": "fal",
                                "scene": SCENE}, sort_keys=True) + "\n")
        print(f"{name}: {est:.2f} USD ({SCENE} total {total + est:.2f})", flush=True)


def background(ai: np.ndarray, bgc: np.ndarray) -> np.ndarray:
    """The drawing's background: pixels of its corner colour connected to the image's top or sides. A cream mug or
    a white body is as pale as the background but enclosed by its outline, so it is never taken for it (13:3:2d)."""
    near = np.abs(ai - bgc).sum(2) < 36
    lab, _ = ndimage.label(near)
    border = set(np.unique(np.concatenate([lab[0], lab[:, 0], lab[:, -1]]))) - {0}
    return np.isin(lab, list(border))


def band_top(tops: dict[int, int], edge: np.ndarray, h: int):
    """The lowest line (a function of x, drawing px) an outline ending on the band may reach and still be the seam
    under the character, not an arm, mitten or mug resting on the table (13:3:2d): the band's top, fitted where
    background sits right above the green (`edge` marks the band's own drawn edge there, which is cleaned), plus
    that edge's thickness and 0.5% of the height. Without such columns, the lowest tenth of the green's tops."""
    xs = [x for x in tops if edge[:, x].any()]
    if len(xs) >= 20:
        ys = [int(np.flatnonzero(edge[:, x])[0]) for x in xs]
        thick = float(np.median([tops[x] - y for x, y in zip(xs, ys)]))
        m, b = np.polyfit(xs, ys, 1)
        return lambda x: m * x + b + thick + 0.005 * h
    if not tops:
        return None
    y = float(np.percentile(list(tops.values()), 10)) + 0.005 * h
    return lambda x: y


def restore_outlines(path: Path) -> int:
    """Undo the old cleaning where it painted the outline of an arm, mitten or mug resting on the table (13:3:2d):
    the cleaner paints exact (0, 255, 0) while Nano Banana's green never is, so every cleaned pixel is known; those
    below `band_top`'s seam line go back to the outline ink. Runs once (a `.restored` marker).
    Returns the pixels restored."""
    done = path.with_suffix(".restored")
    if done.exists() or not path.with_suffix(".clean").exists():
        return 0
    a = np.asarray(Image.open(path).convert("RGB")).copy()
    ai = a.astype(int)
    h = a.shape[0]
    painted = (ai[..., 0] == 0) & (ai[..., 1] == 255) & (ai[..., 2] == 0)
    green = (ai[..., 1] > 150) & (ai[..., 0] < 120) & (ai[..., 2] < 120)
    bgc = np.median(np.concatenate([ai[:8, :8].reshape(-1, 3), ai[:8, -8:].reshape(-1, 3)]), 0)
    bg = background(ai, bgc)
    tops, edge = {}, np.zeros_like(green)
    for x in range(a.shape[1]):
        col = np.flatnonzero(green[:, x] & ~painted[:, x])  # Nano Banana's own green
        if not len(col):
            continue
        tops[x] = int(col[0])
        p = np.flatnonzero(painted[:, x])
        if len(p) and p[0] > 0 and bg[p[0] - 1, x]:
            edge[p[0], x] = True  # a cleaned band edge under background
    line = band_top(tops, edge, h)
    if line is None:
        done.write_text("")
        return 0
    lum = ai.sum(2)
    ink = tuple(int(v) for v in np.median(a[lum < 200].reshape(-1, 3), 0)) if (lum < 200).any() else (40, 36, 44)
    # the cleaned outline runs (not the band's edge under background), joined into strokes: a stroke that dips
    # below the seam line is an outline of something on the table and comes back whole, so no green sliver is
    # left where it crosses the seam zone; a stroke along the top line stays cleaned
    runs = painted & ~ndimage.binary_dilation(edge, structure=np.ones((3, 1), bool), iterations=max(1, int(0.03 * h)))
    lab, n = ndimage.label(runs, structure=np.ones((3, 3), bool))
    back = np.zeros_like(painted)
    if n:
        yy, xx = np.nonzero(lab)
        low = np.zeros(n + 1, bool)
        np.logical_or.at(low, lab[yy, xx], yy > line(xx))
        near = ndimage.binary_dilation(~green & ~bg, iterations=2)
        touch = np.zeros(n + 1, bool)
        touch[np.unique(lab[runs & near])] = True
        back = (low & touch)[lab] & runs
        # one outline's thickness per column: the old walk also swept up Nano Banana's dark-green contact shadow
        # under a mug or mitten, which must not come back as ink streaks
        thick = max(6, int(0.009 * h))
        for x in np.flatnonzero(back.any(0)):
            back[np.flatnonzero(back[:, x])[0] + thick:, x] = False
        # columns the cap split, and the light flecks of columns the old walk skipped, between restored ink in a row
        back |= ndimage.binary_closing(back, structure=np.ones((1, 25), bool))
        # a narrow slit left between a restored outline and the object's own fill (a mug's side)
        body = ~green & ~bg
        back |= ndimage.binary_closing(back | body, structure=np.ones((1, 11), bool)) & painted & \
            ndimage.binary_dilation(back, iterations=12)
    a[back] = ink
    # a restored outline's top is as ragged as the old walk was: light gaps of up to 25 px between restored ink in a
    # row, on or below the seam line, are inked too, so no flecks of the mug's colour show along its bottom
    yy = np.mgrid[0:h, 0:a.shape[1]][0]
    xs = np.arange(a.shape[1])
    below = yy > np.array([line(x) for x in xs])[None, :] - max(6, int(0.009 * h))
    inked = (np.abs(a.astype(int) - ink).sum(2) < 12) & below
    now = a.astype(int)
    table = (now[..., 1] > 150) & (now[..., 0] < 120) & (now[..., 2] < 120)  # the band between things stays
    gaps = ndimage.binary_closing(inked, structure=np.ones((1, 25), bool)) & ~inked & below & ~table
    a[gaps] = ink
    if back.any() or gaps.any():
        Image.fromarray(a).save(path)
    done.write_text("")
    return int(back.sum() + gaps.sum())


def drop_ticks(path: Path) -> int:
    """Paint green the short dark dashes left along the table's top line under the character (13:3:2d): pieces of
    the old bottom outline that neither cleaning nor `restore_outlines` joined to anything, which the renderer draws
    as tick marks along the table. A dash is a dark piece lying within a few outline thicknesses of the seam line,
    narrower than 6% of the width and touching no dark stroke outside that strip, so a mug's or mitten's bottom
    outline, joined to its sides, is kept. Runs once (a `.ticks` marker). Returns the pixels painted."""
    done = path.with_suffix(".ticks")
    if done.exists():
        return 0
    a = np.asarray(Image.open(path).convert("RGB")).copy()
    ai = a.astype(int)
    h, w = a.shape[:2]
    painted = (ai[..., 0] == 0) & (ai[..., 1] == 255) & (ai[..., 2] == 0)
    green = (ai[..., 1] > 150) & (ai[..., 0] < 120) & (ai[..., 2] < 120)
    bgc = np.median(np.concatenate([ai[:8, :8].reshape(-1, 3), ai[:8, -8:].reshape(-1, 3)]), 0)
    bg = background(ai, bgc)
    tops, edge = {}, np.zeros_like(green)
    for x in range(w):
        col = np.flatnonzero(green[:, x] & ~painted[:, x])
        if not len(col):
            continue
        tops[x] = int(col[0])
        p = np.flatnonzero(painted[:, x])
        if len(p) and p[0] > 0 and bg[p[0] - 1, x]:
            edge[p[0], x] = True
    line = band_top(tops, edge, h)
    if line is None:
        done.write_text("")
        return 0
    thick = max(6, int(0.009 * h))
    yy = np.mgrid[0:h, 0:w][0]
    ly = np.array([line(x) for x in range(w)])[None, :]
    strip = (yy > ly - 4 * thick) & (yy < ly + 2 * thick)
    dark = (ai.sum(2) < 300) & ~green
    lab, n = ndimage.label(dark & strip, structure=np.ones((3, 3), bool))
    out = dark & ~strip
    fix = np.zeros_like(dark)
    near_green = ndimage.binary_dilation(green, iterations=3)
    for i, sl in enumerate(ndimage.find_objects(lab), start=1):
        if sl is None or sl[1].stop - sl[1].start >= 0.06 * w:
            continue
        c = lab[sl] == i
        y0, y1 = max(0, sl[0].start - 3), min(h, sl[0].stop + 3)
        x0, x1 = max(0, sl[1].start - 3), min(w, sl[1].stop + 3)
        cg = np.zeros((y1 - y0, x1 - x0), bool)
        cg[sl[0].start - y0:sl[0].stop - y0, sl[1].start - x0:sl[1].stop - x0] = c
        cg = ndimage.binary_dilation(cg, iterations=2)
        if (cg & out[y0:y1, x0:x1]).any() or not (cg & near_green[y0:y1, x0:x1]).any():
            continue
        fix[sl] |= c
    if fix.any():
        a[ndimage.binary_dilation(fix, iterations=1) & ~bg] = (0, 255, 0)
        Image.fromarray(a).save(path)
    done.write_text("")
    return int(fix.sum())


def ink_of(a: np.ndarray) -> np.ndarray:
    """The outline ink of a drawing: the median of its dark, not green pixels."""
    ai = a.astype(int)
    dark = (ai.sum(2) < 200) & ~((ai[..., 1] > 150) & (ai[..., 0] < 120) & (ai[..., 2] < 120))
    return np.median(ai[dark], 0) if dark.any() else np.array([40, 36, 44])


def match_ink(path: Path, rest: Path, tol: int = 45) -> bool:
    """Redraw a pose's outlines in its base drawing's ink (13:3:2d): Nano Banana sometimes draws a pose's outlines
    black round a body whose base has maroon ones (spirit-cloud's hold), and the outline then changes colour when the
    pose changes. Dark pixels move toward the base's ink by how dark they are, so antialiased edges follow. Runs once
    (a `.ink` marker). Returns whether anything changed."""
    done = path.with_suffix(".ink")
    if done.exists():
        return False
    a = np.asarray(Image.open(path).convert("RGB")).astype(float)
    want, have = ink_of(np.asarray(Image.open(rest).convert("RGB"))), ink_of(a.astype(np.uint8))
    changed = False
    if np.abs(want - have).sum() > tol:
        t = np.clip(1 - (a.sum(2) - have.sum()) / 360.0, 0, 1)[..., None]
        green = (a[..., 1] > 150) & (a[..., 0] < 120) & (a[..., 2] < 120)
        t[green] = 0
        Image.fromarray(np.clip(a + (want - have) * t, 0, 255).astype(np.uint8)).save(path)
        changed = True
    done.write_text("")
    return changed


# A mug whose bottom the old cleaning left notched or missing (13:3:2d): its outline's left and right columns at the
# table and the row its bottom repair starts on, in the base drawing's px. The mug stands in the same place in the
# base, hold, raise and raise in-between, so the base's mended bottom is copied into the others.
MUG_MEND = {"bot-heart": (1088, 1437, 1830)}


def mend_mug(out: Path, x0: int, x1: int, ytop: int) -> None:
    """Redraw a resting mug's bottom (13:3:2d): its outer edge is fitted as a smooth curve on the columns where the
    base drawing kept it, drawn one outline thick in the base's ink, the fill above it continued down where it was
    green or ragged ink, and the mended region copied into each pose that has the mug in the same place. Runs once
    (a `mug.mended` marker in the folder)."""
    done = out / "mug.mended"
    if done.exists():
        return
    rest = np.asarray(Image.open(out / "rest.png").convert("RGB")).copy()
    ai = rest.astype(int)
    h = rest.shape[0]
    dark = ai.sum(2) < 200
    green = (ai[..., 1] > 150) & (ai[..., 0] < 120) & (ai[..., 2] < 120)
    thick = max(6, int(0.0085 * h))
    xs, ys = [], []
    for x in range(x0 + 12, x1 - 12):
        d = np.flatnonzero(dark[ytop:ytop + 160, x])
        if len(d):
            xs.append(x)
            ys.append(ytop + int(d[-1]))
    xs, ys = np.array(xs), np.array(ys)
    c = np.polyfit(xs, ys, 2)
    res = np.abs(np.polyval(c, xs) - ys)
    keep = res <= max(3.0, float(np.percentile(res, 70)))
    c = np.polyfit(xs[keep], ys[keep], 2)
    win = ai[ytop:ytop + 160, x0:x1 + 1]
    ink = np.median(win[dark[ytop:ytop + 160, x0:x1 + 1]], 0).astype(np.uint8)
    for x in range(x0 + 6, x1 - 5):
        yb = int(round(np.polyval(c, x)))
        fill = None
        for y in range(yb - thick - 1, ytop - 60, -1):  # the fill just above the bottom, from the base
            if not dark[y, x] and not green[y, x]:
                fill = rest[y, x].copy()
                break
        if fill is not None:
            for y in range(max(ytop, yb - thick - 40), yb - thick):
                if green[y, x] or dark[y, x]:
                    rest[y, x] = fill
        rest[yb - thick:yb + 1, x] = ink
        for y in range(yb + 1, yb + 8):  # nothing of the old ragged bottom below the new one
            if dark[y, x] or not green[y, x]:
                rest[y, x] = (1, 252, 1)
    Image.fromarray(rest).save(out / "rest.png")
    for name in ("hold", "raise", "mid"):
        p = out / f"{name}.png"
        if not p.exists():
            continue
        a = np.asarray(Image.open(p).convert("RGB")).copy()
        a[ytop:, x0 + 6:x1 - 5] = rest[ytop:, x0 + 6:x1 - 5]
        Image.fromarray(a).save(p)
    done.write_text("")


def clean_band(path: Path, max_line: int = 90, max_outline: int = 36) -> int:
    """Paint the dark line along the green band's top green (13:3:2d). Where background sits above it, Nano Banana
    draws the band's edge about 30 px thick at 2K, which hides the band's edge from the measuring and would leave a
    dark bar across the frame; where the character sits on the band, its own bottom outline (about 20 px) would be
    drawn by the renderer as a seam along the table top. An outline run is painted only when it is short and clearly
    darker than what is above it, so a dark-bodied character keeps its fill. Runs once per drawing (a `.clean`
    marker beside it), since a second pass would eat further into the outline. Returns the pixels changed."""
    done = path.with_suffix(".clean")
    if done.exists():
        return 0
    im = Image.open(path).convert("RGB")
    a = np.asarray(im).copy()
    ai = a.astype(int)
    lum = ai.sum(2)
    green = (ai[..., 1] > 150) & (ai[..., 0] < 120) & (ai[..., 2] < 120)
    bgc = np.median(np.concatenate([ai[:8, :8].reshape(-1, 3), ai[:8, -8:].reshape(-1, 3)]), 0)
    bg = background(ai, bgc)
    fix = np.zeros_like(green)
    tops = {}
    for x in range(a.shape[1]):
        col = np.flatnonzero(green[:, x])
        if not len(col):
            continue
        y = int(col[0])
        tops[x] = y
        k = y - 1
        while k >= 0 and y - k <= max_line and not bg[k, x] and not green[k, x]:
            k -= 1
        if k >= 0 and bg[k, x] and y - 1 > k and (lum[k + 1:y, x] < 300).mean() > 0.6:
            fix[k + 1:y, x] = True  # the band's own edge under background
    line = band_top(tops, fix, a.shape[0])
    for x, y in tops.items():
        if fix[:, x].any() or line is None or y > line(x):
            continue  # done above, or an arm, mitten or mug resting on the table: its outline stays (13:3:2d)
        k = y - 1
        while k >= 0 and y - k <= max_outline + 1 and lum[k, x] < 170:
            k -= 1
        if k >= 0 and y - 1 > k and y - 1 - k <= max_outline and lum[k, x] - lum[k + 1:y, x].mean() > 60:
            fix[k + 1:y, x] = True  # the character's bottom outline sitting on the band's top line
    if fix.any():
        # columns the walk missed between cleaned ones (a ragged outline) would leave dark specks along the table
        fix |= ndimage.binary_closing(fix, structure=np.ones((1, 15), bool)) & (lum < 200)
        a[fix] = (0, 255, 0)
        Image.fromarray(a).save(path)
    done.write_text("")
    path.with_suffix(".restored").write_text("")  # cleaned by this code: nothing for `restore_outlines` to undo
    return int(fix.sum())


def nano_banana(out: Path, name: str, prompt: str, images: list[Path], seed: int) -> Path:
    path = out / f"{name}.png"
    if path.exists():
        return path
    from ..providers.fal import FalQueue

    _book(f"{out.parent.name}/{out.name}/{name}", NB_USD)
    q = FalQueue(tomllib.loads((STUDIO / "providers.toml").read_text())["fal"])
    res = q.run(B.NB_MODEL, {"prompt": prompt, "image_urls": [B._data_uri(p) for p in images], "num_images": 1,
                             "resolution": "2K", "output_format": "png", "seed": seed, "aspect_ratio": "3:4"})
    Image.open(io.BytesIO(q.download(res["images"][0]["url"]))).convert("RGB").save(path)
    (out / f"{name}.txt").write_text(prompt + "\n")
    clean_band(path)
    return path


def whiten_eyes(out: Path) -> bool:
    """Give dot eyes a white (13:3:2d): where the segmentation's eye regions hold only a dark dot, draw a white oval
    with an outline round each dot in the base (and the same oval in cyan in the segmentation), so the pupil has room
    to move. Returns whether anything was drawn."""
    rest = M.load_rgb(out / "rest.png")
    h, w = rest.shape[:2]
    seg_im = Image.open(out / "seg.png").convert("RGB")
    seg = M.load_rgb(out / "seg.png", (w, h))
    dx, dy, _ = M.shift_between(rest, seg, slice(int(h * 0.55), h))
    m = M.seg_masks(M.translate(seg, dx, dy))
    head = M.head_mask(m, h)
    if head is None:
        return False
    eyes = M.components(m["cyan"] & head, 2, max(40, int(head.sum() * 0.0008)))
    if len(eyes) != 2:
        return False
    lum = rest.astype(int).sum(2)
    ink = tuple(int(v) for v in np.median(rest[lum < 200].reshape(-1, 3), 0)) if (lum < 200).any() else (40, 36, 44)
    base = Image.fromarray(rest.copy())
    d, ds = ImageDraw.Draw(base), ImageDraw.Draw(seg_im)
    sx, sy = seg_im.width / w, seg_im.height / h
    line = max(6, round(0.004 * h))
    for _, x0, y0, x1, y1 in eyes:
        cx, cy, rx, ry = (x0 + x1) / 2, (y0 + y1) / 2, (x1 - x0) * 0.85, (y1 - y0) * 0.72
        box = [cx - rx, cy - ry, cx + rx, cy + ry]
        d.ellipse(box, fill=(252, 252, 250), outline=ink, width=line)
        ds.ellipse([(box[0] + dx) * sx, (box[1] + dy) * sy, (box[2] + dx) * sx, (box[3] + dy) * sy], fill=(0, 255, 255))
    a = np.asarray(base).copy()
    dot = (lum < 260) & ndimage.binary_dilation(m["cyan"], iterations=3)
    a[dot] = rest[dot]  # the pupils go back on top of the whites
    Image.fromarray(a).save(out / "rest.png")
    seg_im.save(out / "seg.png")
    (out / "eyes_whitened.txt").write_text("white ovals drawn round dot eyes (13:3:2d)\n")
    return True


def precheck(out: Path) -> None:
    """Measure the base and its segmentation alone (the base stands in for the hold drawing), so a base the rig
    cannot use is rejected before any pose is paid for."""
    tmp = out / "precheck"
    tmp.mkdir(exist_ok=True)
    for n, src in (("rest", "rest"), ("hold", "rest"), ("seg", "seg")):
        shutil.copy(out / f"{src}.png", tmp / f"{n}.png")
    try:
        M.measure(tmp)
    except M.KitRejected as e:
        if "no white with a pupil" not in str(e) or (out / "eyes_whitened.txt").exists() or not whiten_eyes(out):
            raise
        shutil.rmtree(tmp)
        return precheck(out)
    finally:
        if tmp.exists():
            shutil.rmtree(tmp)


def draw_base(out: Path, design: Path, seed: int, note: str = "") -> None:
    out.mkdir(parents=True, exist_ok=True)
    nano_banana(out, "rest", SEAT.format(style=STYLE, look=LOOK + (f". {note}" if note else "")), [design], seed + 1)
    nano_banana(out, "seg", SEG, [out / "rest.png"], seed + 2)
    precheck(out)


def draw_poses(out: Path, design: Path, seed: int) -> None:
    for k, p in enumerate(POSES):
        nano_banana(out, p, POSE.format(what=POSES[p]), [out / "rest.png", design], seed + 10 + k)


def draw_mids(out: Path, seed: int) -> None:
    for k, (m, (src, to, what)) in enumerate(MIDS.items()):
        if (out / f"{to}.png").exists():
            nano_banana(out, m, MID.format(what=what), [out / f"{src}.png", out / f"{to}.png"], seed + 20 + k)


def calls_per_kit() -> int:
    return 2 + len(POSES) + len(MIDS)


def build_one(ch: D.Character, design: Path, base: Path, seed: int, retries: int = 2) -> Path:
    """Phase 1 of a kit in `base/<id>/drawn*`: a base and segmentation that pass the precheck (redrawn with new seeds
    up to `retries` times, 0.30 USD each), then raise, hold and sip. Returns the folder."""
    ok = base / ch.id / "base_ok"
    if ok.exists():
        out = base / ch.id / ok.read_text().strip()
    else:
        for attempt in range(retries + 1):
            out = base / ch.id / ("drawn" if attempt == 0 else f"drawn_{attempt}")
            if (out / "rejected.txt").exists():
                continue
            try:
                draw_base(out, design, seed + 1000 * attempt, ch.note)
                ok.write_text(out.name + "\n")
                break
            except M.KitRejected as e:
                print(f"{ch.id} base {attempt}: rejected: {e}", flush=True)
                (out / "rejected.txt").write_text(str(e) + "\n")
        else:
            raise M.KitRejected(f"{ch.id}: every base was rejected")
    seed += 1000 * (0 if out.name == "drawn" else int(out.name.rsplit("_", 1)[1]))
    draw_poses(out, design, seed)
    return out


def on_screen(kit: dict) -> list[tuple[int, float, float, float]]:
    """(slot, crown y, head left x, head right x) on the 1280x720 frame, by the renderer's own sizing (13:3:2d)."""
    from ..kit import load as KL

    out = []
    for slot in (0, 1):
        k = kit if slot == 0 else KL.mirror(kit)
        c = KL.char_cfg(k, slot, "check")
        m, b = k["band"]
        x0, y0, x1, _ = k["head_box"]
        xc = (x0 + x1) / 2
        out.append((slot, c.band_to - (m * xc + b - k.get("crown_y", y0)) * c.scale, c.x_at[1] + (x0 - xc) * c.scale,
                    c.x_at[1] + (x1 - xc) * c.scale))
    return out


def check_screen(kit: dict) -> None:
    """The renderer sizes a kit by eye line to chin (13:3:1d); a short face on a tall round body could then be drawn
    past the top or sides of the frame, which this refuses."""
    for slot, crown, left, right in on_screen(kit):
        if crown < 8 or left < 0 or right > 1280:
            raise M.KitRejected(f"slot {slot} would draw the head off the frame (crown y {crown:.0f}, x {left:.0f} to {right:.0f})")


SIZE_BAND = (300, 400)  # crown-to-table height on the 1280x720 screen every default character is drawn within, from
# the figure's real top (`crown_y`: antenna, ears, horns and hats included), 13:3:2d
SCALE_BAND = (0.21, 0.29)  # drawing px to screen px for every default kit, so their mugs stay alike (13:3:2d)
CROWN_MIN = 60.0  # screen y the crown (ears, horns, hat or antennae included) may rise to; the built-in rigs' is 65 to 85


def fit_screen(kit: dict) -> dict:
    """Lower the kit's sizing chin (`nb_chin`) where needed so the renderer's eye-line-to-chin sizing (13:3:1d) keeps
    the crown at or below `CROWN_MIN` in both slots (13:3:2d). The chin is also the head's tilt pivot, which then sits
    a little lower in the round body; a kit already small enough is unchanged."""
    from ..kit import load as KL
    from ..styletest import take2 as T
    from ..styletest import take3 as K3

    eye_y = sum((b[1] + b[3]) / 2 for b in kit["features"]["eyes"]) / len(kit["features"]["eyes"])
    need = kit["nb_chin"][1] - eye_y
    for slot, ref in ((0, T.ADA), (1, T.BRAM)):
        k = kit if slot == 0 else KL.mirror(kit)
        m, b = k["band"]
        x0, y0, x1, _ = k["head_box"]
        span = m * (x0 + x1) / 2 + b - k.get("crown_y", y0)  # crown to band, in drawing px
        ref_e2c = KL._eye_to_chin(K3.FEATURES[ref.name]["eyes"], ref.nb_chin) * ref.scale
        need = max(need, ref_e2c * span / (ref.band_to - CROWN_MIN))
    if need > kit["nb_chin"][1] - eye_y + 0.5:
        kit = dict(kit, nb_chin=[kit["nb_chin"][0], int(np.ceil(eye_y + need))], sized_by=f"crown at screen y {CROWN_MIN:.0f}")
    return kit


def crown_y(rest: Path) -> int:
    """The figure's real top in its base drawing (antenna, ears, horns and hats included), by the renderer's own
    measure (`kit.load.figure_top`, 13:3:3b), so the kit and the renderer agree on one crown (13:3:2d)."""
    from ..kit import load as KL

    top = KL.figure_top(rest)
    if top is None:
        raise M.KitRejected("no figure in the base drawing")
    return top


def finish_one(ch: D.Character, out: Path, seed: int, mids: bool) -> dict:
    """Phase 2: the in-betweens (when `mids`), then measuring every drawing present."""
    if mids:
        seed += 1000 * (0 if out.name == "drawn" else int(out.name.rsplit("_", 1)[1]))
        draw_mids(out, seed)
    for p in out.glob("*.png"):
        restore_outlines(p)
        clean_band(p)
        drop_ticks(p)
    for p in out.glob("*.png"):
        if p.stem not in ("rest", "seg"):
            match_ink(p, out / "rest.png")
    if out.parent.name in MUG_MEND:
        mend_mug(out, *MUG_MEND[out.parent.name])
    try:
        kit = M.write(out)
    except M.KitRejected as e:
        if "no white with a pupil" not in str(e) or (out / "eyes_whitened.txt").exists() or not whiten_eyes(out):
            raise
        kit = M.write(out)
    top = crown_y(out / "rest.png")
    hb = kit["head_box"]
    # the head box's top is only the crown for sizing, so it is raised to the real top too: a renderer that predates
    # `crown_y` then sizes the kit the same way
    kit = dict(kit, size_band=list(SIZE_BAND), scale_band=list(SCALE_BAND), crown_y=top,
               head_box=[hb[0], min(hb[1], top), hb[2], hb[3]])
    kit = fit_screen(kit)
    check_screen(kit)
    (out / "kit.json").write_text(json.dumps(kit, indent=1))
    (out.parent / "drawn_ok").write_text(out.name + "\n")
    return kit


TABLE_RGB = (209, 146, 103)  # the café's drawn table top (5:4:20d, sampled where the plate's table stands)


def preview(rest: Path, dest: Path, height: int = 512, material: str = "wood") -> None:
    """The scheme's base drawing, 512 px tall, with the green band drawn as the date renderer draws the café table
    (13:3:2e, 5:4:23f): an outlined top with the same texture, a darker front lip, and a soft shadow under what rests
    on it."""
    from ..styletest import take3 as K3

    a = np.asarray(Image.open(rest).convert("RGB")).copy()
    h, w = a.shape[:2]
    ai = a.astype(int)
    green = P.key_green(a) | ((ai[..., 1] > ai[..., 0] * 1.6) & (ai[..., 1] > 120) & (ai[..., 2] < 90))
    rows = np.flatnonzero(green.mean(1) > 0.05)
    if not len(rows):
        Image.fromarray(a).resize((round(w * height / h), height), Image.LANCZOS).save(dest, optimize=True)
        return
    y0 = int(rows[0])
    k = max(1, round(h / 600))
    bgc = np.median(np.concatenate([ai[:8, :8].reshape(-1, 3), ai[:8, -8:].reshape(-1, 3)]), 0)
    yy = np.mgrid[0:h, 0:w][0]
    # the table: green, or background colour below the band's top, in regions that reach the band or the bottom; a
    # cream mug enclosed by its outline stays the mug
    near = (np.abs(ai - bgc).sum(2) < 70) & ~green & (yy >= y0)
    lab, _ = ndimage.label(near)
    floor = set(np.unique(lab[-1])) - {0}  # background showing below the band, reaching the image's bottom
    table = (green & (yy >= y0 - 20 * k)) | np.isin(lab, list(floor))
    cand = table | near
    lip_y = y0 + int((h - y0) * 0.66)
    rgb = a.astype(np.float32)
    top = table & (yy < lip_y)
    rgb[top] = TABLE_RGB
    K3.texture_top(rgb, top, w / 2, lip_y, w * 0.7, (lip_y - y0) * 1.04, TABLE_RGB, material, k)
    rim = tuple(int(v * 0.8) for v in TABLE_RGB)
    K3.texture_lip(rgb, table & (yy >= lip_y), rim, material, k, lip_y, h)
    # what rests on the table casts a soft shadow onto it, as `contact_shadow` does in the renderer
    thing = ~table & ~cand & (yy >= y0 - 40 * k)
    sh = ndimage.gaussian_filter(np.roll(thing.astype(np.float32), 6 * k, axis=0), 5 * k)
    rgb[table] *= (1 - 0.3 * np.clip(sh[table], 0, 1))[:, None]
    rgb[green & ~table] = TABLE_RGB  # stray keying green left above the band
    out = rgb.clip(0, 255).astype(np.uint8)
    ink = np.array(K3.INK, np.uint8)
    lw = 3 * k
    for x in range(w):  # the top's back edge where background shows above it, and the lip's edge
        col = np.flatnonzero(table[:, x])
        if len(col) and col[0] <= y0 + 4 * k:
            out[col[0]:col[0] + lw, x] = ink
        if table[lip_y, x]:
            out[lip_y:lip_y + lw, x] = ink
    im = Image.fromarray(out)
    im.resize((round(w * height / h), height), Image.LANCZOS).save(dest, optimize=True)


def pack_schemes(ch: D.Character, base: Path, design: Path, kits: Path) -> list[dict]:
    """Recolour the measured drawings into each scheme and pack `kits/<id>/<scheme>/kit.zip` with a preview."""
    drawn = base / ch.id / (base / ch.id / "drawn_ok").read_text().strip()
    kit = json.loads((drawn / "kit.json").read_text())
    src = P.main_colour(Image.open(drawn / "rest.png"), ch.pale_fill, ch.fill_hue)
    out = []
    for sc in P.SCHEMES:
        d = kits / ch.id / sc.id
        stage = d / "stage"
        if stage.exists():
            shutil.rmtree(stage)
        stage.mkdir(parents=True)
        for name in sorted(set(kit["poses"].values())):
            P.recolour(Image.open(drawn / f"{name}.png"), src, sc, kit["features"]["eyes"]).save(stage / f"{name}.png")
        (stage / "kit.json").write_text(json.dumps(kit, indent=1))
        z = B.pack(stage)
        shutil.move(str(z), d / "kit.zip")
        preview(stage / "rest.png", d / "preview.png")
        shutil.rmtree(stage)
        out.append({"id": sc.id, "name": sc.name,
                    "swatches": P.swatches(Image.open(drawn / "rest.png"), src, sc)})
    return out


def catalog(entries: list[tuple[D.Character, list[dict]]]) -> dict:
    return {"version": 1, "characters": [
        {"id": c.id, "name": c.name, "set": c.set, "presentation": c.presentation, "blurb": c.blurb,
         "default_scheme": "original", "schemes": schemes} for c, schemes in entries]}


def recut(cast: Path, log=print) -> list[str]:
    """Implements 13:3:1f for kits already published: in a mirror of `default_cast/` (`{id}/{scheme}/kit.zip`), each
    character whose head cut is a face set in its body gets `measure.recut`'s cut, worked out once from its original
    scheme's base drawing and written into every scheme's kit.zip (the drawings, sizes and chin unchanged, so
    `kit.json` stays shared by the schemes, 13:3:2c). Returns the `{id}/{scheme}` kits rewritten."""
    done = []
    for z0 in sorted(cast.glob("*/original/kit.zip")):
        cid = z0.parent.parent.name
        with tempfile.TemporaryDirectory() as td:
            k0 = B.unpack(z0, Path(td) / "original")
            kit = json.loads((k0 / "kit.json").read_text())
            new = M.recut(kit, np.asarray(Image.open(k0 / f"{kit['poses']['rest']}.png").convert("RGB")))
            if new is kit:
                log(f"{cid}: head cut kept")
                continue
            for z in sorted((cast / cid).glob("*/kit.zip")):
                k = B.unpack(z, Path(td) / z.parent.name)
                if json.loads((k / "kit.json").read_text()) != kit:
                    raise RuntimeError(f"{cid}/{z.parent.name}: kit.json differs from the original scheme's")
                (k / "kit.json").write_text(json.dumps(new, indent=1))
                shutil.move(str(B.pack(k)), z)
                done.append(f"{cid}/{z.parent.name}")
            log(f"{cid}: head cut redrawn as the whole top ({len(list((cast / cid).glob('*/kit.zip')))} schemes)")
    return done


def main(argv: list[str]) -> int:
    if argv and argv[0] == "--recut":
        print("\n".join(recut(Path(argv[1]))))
        return 0
    src, out = Path(argv[0]), Path(argv[1])
    only = next((a.split("=", 1)[1] if "=" in a else argv[i + 1] for i, a in enumerate(argv) if a.startswith("--only")), None)
    workers = int(next((argv[i + 1] for i, a in enumerate(argv) if a == "--workers"), "3"))
    chars = [c for c in D.CHARACTERS if not only or c.id in only.split(",")]
    designs = D.cut(src, out / "designs")
    base, kits = out / "work", out / "kits"
    todo = [c for c in chars if not (base / c.id / "drawn_ok").exists()]
    est = len(todo) * calls_per_kit() * NB_USD
    print(f"{len(todo)} kits to draw, about {est:.2f} USD without redraws (base redraws 0.30 each); {SCENE} spent {spent():.2f} of {CAP_USD}", flush=True)
    if "--dry" in argv:
        return 0
    failed = []
    if "--remeasure" in argv:
        # no paid calls: clean, measure, fit and check every drawn kit again with the current code (13:3:2d)
        for c in chars:
            ok = base / c.id / "drawn_ok"
            if not ok.exists():
                continue
            try:
                finish_one(c, base / c.id / ok.read_text().strip(), 0, False)
                print(f"{c.id}: kit re-measured", flush=True)
            except Exception as e:
                ok.unlink()
                failed.append((c.id, str(e)[:300]))
    elif "--pack-only" not in argv:
        seeds = {c.id: 7000 + 100 * i for i, c in enumerate(D.CHARACTERS)}
        drawn: dict[str, Path] = {}
        # Phase 1 for every kit first (base, check, raise, hold, sip), so the cap is never spent on in-betweens
        # while a kit still lacks its required drawings.
        with cf.ThreadPoolExecutor(workers) as ex:
            futs = {ex.submit(build_one, c, designs[c.id], base, seeds[c.id]): c for c in todo}
            for f in cf.as_completed(futs):
                try:
                    drawn[futs[f].id] = f.result()
                    print(f"{futs[f].id}: base and poses drawn", flush=True)
                except Exception as e:  # keep the other kits going; report at the end
                    failed.append((futs[f].id, str(e)[:300]))
        mids = "--no-mids" not in argv
        for c in todo:
            if c.id not in drawn:
                continue
            try:
                finish_one(c, drawn[c.id], seeds[c.id], mids and spent() + len(MIDS) * NB_USD <= CAP_USD)
                print(f"{c.id}: kit measured", flush=True)
            except Exception as e:
                failed.append((c.id, str(e)[:300]))
    entries = []
    for c in D.CHARACTERS:
        if (base / c.id / "drawn_ok").exists():
            entries.append((c, pack_schemes(c, base, designs[c.id], kits)))
    (kits / "catalog.json").write_text(json.dumps(catalog(entries), indent=1))
    print(f"packed {len(entries)} characters x {len(P.SCHEMES)} schemes; {SCENE} spent {spent():.2f}", flush=True)
    for cid, err in failed:
        print(f"FAILED {cid}: {err}", flush=True)
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
