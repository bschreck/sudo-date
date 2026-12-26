"""Free flat-illustration restyle of the café plate: mean-shift and k-means turn the render into flat paint shapes,
small islands merge into their neighbours, contrast is restored on lightness only, fills are pulled toward concept 7's
palette, and strong shape boundaries get a warm line lighter than the characters', so the room sits behind them.
The table, candle and mugs are drawn as vector shapes in flat2d.py, where the forearms rest. (The object-ID pass is not used: it does not
line up with plate.png.)

Run: python -m dma_studio.styletest.restyle PLATE_DIR [CONCEPT_PNG]
"""

from __future__ import annotations

import sys
from pathlib import Path

import cv2
import numpy as np
from PIL import Image
from scipy import ndimage

LINE = np.array([74, 46, 38], float)
PALETTE_PULL = 0.2
MIN_TONE = 200
EDGE_DE = 26.0
EDGE_MIN = 60


def contrast(a: np.ndarray, sat: float = 1.1) -> np.ndarray:
    """Stretch Lab lightness between its 0.5th and 99.7th percentiles and scale chroma by `sat`, so the plate keeps
    its own colour balance."""
    lab = cv2.cvtColor(np.clip(a, 0, 255).astype(np.uint8), cv2.COLOR_RGB2LAB).astype(float)
    lo, hi = np.percentile(lab[..., 0], (0.5, 99.7))
    lab[..., 0] = np.clip(12 + (lab[..., 0] - lo) * (240 / max(hi - lo, 1)), 0, 255)
    lab[..., 1:] = 128 + (lab[..., 1:] - 128) * sat
    return cv2.cvtColor(np.clip(lab, 0, 255).astype(np.uint8), cv2.COLOR_LAB2RGB).astype(float)


def merge_small(lab: np.ndarray, valid: np.ndarray) -> np.ndarray:
    """Every pixel outside `valid` takes the label of the nearest valid pixel."""
    _, (iy, ix) = ndimage.distance_transform_edt(~valid, return_indices=True)
    return lab[iy, ix]


def components(lab: np.ndarray) -> np.ndarray:
    out = np.zeros_like(lab)
    nxt = 0
    for v in np.unique(lab):
        cc, n = ndimage.label(lab == v)
        out[cc > 0] = cc[cc > 0] + nxt
        nxt += n
    return out


def drop_small(lab: np.ndarray, min_px: int) -> np.ndarray:
    parts = components(lab)
    sizes = np.bincount(parts.ravel())
    return merge_small(lab, sizes[parts] >= min_px)


def flatten(rgb: np.ndarray, k: int = 28) -> np.ndarray:
    """Mean-shift, then k-means in Lab: the plate's colours become K flat paint shapes."""
    bgr = cv2.cvtColor(rgb, cv2.COLOR_RGB2BGR)
    ms = cv2.pyrMeanShiftFiltering(bgr, 12, 18, maxLevel=2)
    ms = cv2.pyrMeanShiftFiltering(ms, 8, 14, maxLevel=1)
    pts = cv2.cvtColor(ms, cv2.COLOR_BGR2LAB).reshape(-1, 3).astype(np.float32)
    crit = (cv2.TERM_CRITERIA_EPS + cv2.TERM_CRITERIA_MAX_ITER, 30, 0.5)
    cv2.setRNGSeed(7)
    _, lbl, _ = cv2.kmeans(pts, k, None, crit, 3, cv2.KMEANS_PP_CENTERS)
    lbl = cv2.medianBlur(lbl.reshape(rgb.shape[:2]).astype(np.uint8), 5).astype(np.int64)
    parts = components(lbl)
    sizes = np.bincount(parts.ravel())
    parts = merge_small(parts, sizes[parts] >= MIN_TONE)
    src = cv2.cvtColor(ms, cv2.COLOR_BGR2RGB).astype(float)
    out = np.zeros(src.shape, float)
    for v in np.unique(parts):
        m = parts == v
        out[m] = src[m].mean(0)
    return out


def concept_palette(concept: Path, k: int = 14) -> np.ndarray:
    """Concept 7's own fills (its light page background and near-black ink excluded)."""
    a = np.asarray(Image.open(concept).convert("RGB")).reshape(-1, 3).astype(np.float32)
    bg = a[0]
    lum = a @ np.array([0.299, 0.587, 0.114], np.float32)
    a = a[(np.abs(a - bg).sum(1) > 30) & (lum > 50)]
    crit = (cv2.TERM_CRITERIA_EPS + cv2.TERM_CRITERIA_MAX_ITER, 30, 0.5)
    cv2.setRNGSeed(7)
    _, _, cent = cv2.kmeans(a, k, None, crit, 3, cv2.KMEANS_PP_CENTERS)
    return cent.astype(float)


def restyle(plate_dir: Path, concept: Path | None = None) -> Path:
    rgb = np.asarray(Image.open(plate_dir / "plate.png").convert("RGB")).astype(float)
    out = contrast(flatten(contrast(rgb).astype(np.uint8)), 1.0)
    if concept is not None:
        # pull every shape toward the nearest concept-7 fill, so room and characters share one palette
        pal = concept_palette(concept)
        flat = out.reshape(-1, 3)
        near = pal[np.argmin(((flat[:, None, :] - pal[None]) ** 2).sum(2), axis=1)]
        out = (flat + (near - flat) * PALETTE_PULL).reshape(out.shape)
    # outlines only where neighbouring paint shapes differ strongly, so silhouettes read but textures don't
    labc = cv2.cvtColor(np.clip(out, 0, 255).astype(np.uint8), cv2.COLOR_RGB2LAB).astype(float)
    dx = np.zeros(labc.shape[:2])
    dx[:, 1:] = np.linalg.norm(labc[:, 1:] - labc[:, :-1], axis=2)
    dy = np.zeros_like(dx)
    dy[1:] = np.linalg.norm(labc[1:] - labc[:-1], axis=2)
    edges = drop_small_edges(np.maximum(dx, dy) > EDGE_DE)
    ew = ndimage.gaussian_filter(edges.astype(float), 0.55)
    ew = np.clip(ew * 1.8, 0, 0.7)[..., None]
    out = out * (1 - ew) + LINE * ew
    path = plate_dir / "plate_flat.png"
    Image.fromarray(np.clip(out, 0, 255).astype(np.uint8)).save(path)
    return path


def drop_small_edges(edges: np.ndarray) -> np.ndarray:
    cc, _ = ndimage.label(edges, structure=np.ones((3, 3)))
    sizes = np.bincount(cc.ravel())
    keep = sizes >= EDGE_MIN
    keep[0] = False
    return keep[cc]


if __name__ == "__main__":
    print(restyle(Path(sys.argv[1]), Path(sys.argv[2]) if len(sys.argv) > 2 else None))
