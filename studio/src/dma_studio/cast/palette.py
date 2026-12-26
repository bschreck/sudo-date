"""Implements 13:3:2c, 13:3:2g.

Colour schemes for the default characters, at no generation cost. A scheme recolours a character's main body colour
(the most common coloured fill inside the figure, with its shadow tone) to a new hue. Outlines, eyes, accessories
in other colours, the green table band and the background are left alone. The same source colour and mask rule apply
to every drawing of a kit, so all poses stay consistent.
"""

from __future__ import annotations

from dataclasses import dataclass

import numpy as np
from PIL import Image, ImageDraw
from scipy import ndimage


@dataclass(frozen=True)
class Scheme:
    id: str
    name: str
    hue: float | None  # target hue in degrees; None keeps the original
    sat: float  # target saturation for the main colour's mid tone
    val: float = 1.0  # brightness scale
    lift: float = 0.0  # least brightness (0..1) of the recoloured fill's mid tone: a warm light hue on a grey or muted
    # fill stays as dark as that fill and reads olive or brown, not butter or tangerine (13:3:2c)


SCHEMES: tuple[Scheme, ...] = (
    Scheme("original", "Original", None, 0.0),
    Scheme("rose", "Rose", 345, 0.45),
    Scheme("tangerine", "Tangerine", 24, 0.6, lift=0.86),
    Scheme("butter", "Butter", 46, 0.5, lift=0.93),
    Scheme("mint", "Mint", 168, 0.32),
    Scheme("sky", "Sky", 205, 0.45),
    Scheme("lavender", "Lavender", 268, 0.35),
    Scheme("midnight", "Midnight", 228, 0.45, 0.6),
)


def _hsv(a: np.ndarray) -> np.ndarray:
    return np.asarray(Image.fromarray(a, "RGB").convert("HSV")).astype(np.float32)


def figure_mask(img: Image.Image, tol: int = 28) -> np.ndarray:
    """True inside the figure: everything not connected to the image border through background-coloured pixels."""
    a = np.asarray(img.convert("RGB")).astype(int)
    h, w, _ = a.shape
    corners = np.concatenate([a[:6, :6].reshape(-1, 3), a[:6, -6:].reshape(-1, 3)])
    bg = np.median(corners, 0)
    near = (np.abs(a - bg).sum(2) <= tol * 3)
    m = Image.fromarray(np.where(near, 255, 0).astype(np.uint8), "L").copy()  # fromarray shares a read-only buffer
    for x, y in ((0, 0), (w - 1, 0), (0, h - 1), (w - 1, h - 1), (w // 2, 0)):
        if m.getpixel((x, y)) == 255:
            ImageDraw.floodfill(m, (x, y), 128)
    return np.asarray(m) != 128


def key_green(a: np.ndarray) -> np.ndarray:
    return (a[..., 1] > 180) & (a[..., 0] < 90) & (a[..., 2] < 90)


@dataclass(frozen=True)
class Source:
    """The main body colour of a character: its hue and saturation, in PIL HSV units (0..255)."""
    hue: float
    sat: float
    val: float

    @property
    def grey(self) -> bool:
        return self.sat < 40


def main_colour(img: Image.Image, force_grey: bool = False, hue_hint: float | None = None) -> Source:
    """`force_grey` picks the pale or grey fill even when a coloured fill (such as cream arms) covers more of the figure;
    `hue_hint` (degrees) picks, among the fills covering at least 5% of the coloured figure, the one nearest that hue."""
    a = np.asarray(img.convert("RGB"))
    hsv = _hsv(a)
    fig = figure_mask(img) & ~key_green(a)
    fill = fig & (hsv[..., 2] > 48)  # not outline
    h, s, v = hsv[..., 0][fill], hsv[..., 1][fill], hsv[..., 2][fill]
    col = s >= 40
    if col.sum() > 0.25 * fill.sum() and not force_grey:
        hist = np.bincount((h[col] / 8).astype(int), minlength=32)
        k = int(hist.argmax())
        if hue_hint is not None:
            want = hue_hint / 360 * 256 / 8
            big = np.flatnonzero(hist >= 0.05 * col.sum())
            k = int(min(big, key=lambda b: min(abs(b + 0.5 - want), 32 - abs(b + 0.5 - want))))
        sel = col & ((h / 8).astype(int) == k)
        return Source(float(np.median(h[sel])), float(np.median(s[sel])), float(np.median(v[sel])))
    return Source(0.0, float(np.median(s[~col])) if (~col).any() else 0.0, float(np.median(v[~col])) if (~col).any() else 200.0)


OUTLINE_V = 0.5  # a coloured fill's pixel darker than this share of the fill's brightness is outline, not fill


def body_mask(img: Image.Image, src: Source, hue_tol: float = 14) -> np.ndarray:
    a = np.asarray(img.convert("RGB"))
    hsv = _hsv(a)
    fig = figure_mask(img) & ~key_green(a)
    h, s, v = hsv[..., 0], hsv[..., 1], hsv[..., 2]
    if src.grey:
        # the light low-saturation fill with its highlight and shadow tone, not the outlines (eyes are held by the
        # kit's eye boxes). A tinted fill of another hue (a cream mug held by a grey body) is left alone: the fill's
        # own faint hue is found, and a pixel clearly more saturated than the fill and of another hue is not the body.
        base = fig & (s < 45) & (v > 48) & (np.abs(v - src.val) < 60)
        # The fill's hue is the median of its tinted pixels, and a pixel more saturated than the fill counts as another
        # fill from about 11 degrees of hue away: cafe-mug's cream mug (38 degrees) beside its off-white body and
        # its shadow (21 to 25 degrees) was recoloured with the body in every scheme (13:3:2c).
        # The tint is the commonest hue of the tinted pixels, not their median: a cream mug's paler pixels pulled
        # the median 10 units off spirit-ghost's pinkish-grey shadow, which then kept specks of white (13:3:2c, 13:3:2g)
        tinted = base & (s >= 6)
        if tinted.any():
            hist = np.bincount((h[tinted] / 4).astype(int) % 64, minlength=64).astype(np.float64)
            hist = hist + np.roll(hist, 1) + np.roll(hist, -1)  # bins 4 units wide, smoothed over their neighbours
            k = int(hist.argmax())
            near = tinted & (np.abs((((h / 4) - k - 0.5 + 32) % 64) - 32) <= 1.5)
            ref = float(np.median(h[near]))
        else:
            ref = 0.0
        dref = np.abs(((h - ref + 128) % 256) - 128)
        other = (s >= src.sat + 15) & (dref > 8)
        # and the paler grain inside that other fill goes with it, or the mug comes out speckled with the new colour
        other |= ndimage.uniform_filter(other.astype(np.float32), 9) > 0.35
        m = base & ~other
        loose = fig & (s < 55) & (v > 48) & (np.abs(v - src.val) < 70) & ~other
    else:
        dh = np.abs(((h - src.hue + 128) % 256) - 128)
        # near the fill's own saturation too, so a paler fill of a similar hue (a cream mug or face beside an orange
        # body) is not taken for it; and not far darker than the fill, so a dark outline of the same hue (a maroon
        # line round a coral body) is never speckled with the new colour (13:3:2c)
        dark = max(60.0, OUTLINE_V * src.val)
        m = fig & (dh <= hue_tol) & (s >= max(30.0, 0.45 * src.sat)) & (v > dark)
        loose = fig & (dh <= hue_tol * 1.5) & (s >= max(20.0, 0.35 * src.sat)) & (v > dark)
    # stray unmatched pixels inside the matched fill (paper grain in a flat fill) are filled, so a scheme shows no
    # speckle of the old colour (13:3:2c)
    m = m | ((ndimage.uniform_filter(m.astype(np.float32), 7) > 0.6) & loose)
    if src.grey:
        # a dark grey body's shadow tone sits close to its outline's darkness, so its grain falls either side of the
        # cut and showed as a dark speckle in every scheme (mochi-seal): gaps of a few px inside the matched fill are
        # closed, which an outline, far thicker, never is
        m |= ndimage.binary_closing(m, iterations=4) & fig & (s < 60) & (v > 30) & ~other
        m = _drop_islands(m, other, v > max(110.0, 0.6 * src.val))
    return m


def _drop_islands(m: np.ndarray, other: np.ndarray, light: np.ndarray, frac: float = 0.6) -> np.ndarray:
    """A piece of the matched fill lying inside another fill is that fill's highlight or grain, not the body: a pale
    body's highlight tone matches a cream mug's white highlight stripe and its paler specks, which every scheme painted
    in its own colour on the mug (cafe-mug, 13:3:2c). The body's own pieces are bounded by outlines or background, so a
    small piece is dropped only when the light pixels just round it are mostly the other fill (an outline is saturated
    too, so only light pixels are counted, and a piece ringed by its outline is kept)."""
    lab, n = ndimage.label(m)
    if not n:
        return m
    sizes = np.bincount(lab.ravel())
    small = 0.002 * m.size
    out = m.copy()
    for i, sl in enumerate(ndimage.find_objects(lab), 1):
        if sizes[i] > small:
            continue
        y0, y1 = max(0, sl[0].start - 4), sl[0].stop + 4
        x0, x1 = max(0, sl[1].start - 4), sl[1].stop + 4
        piece = lab[y0:y1, x0:x1] == i
        ring = ndimage.binary_dilation(piece, iterations=3) & ~m[y0:y1, x0:x1] & light[y0:y1, x0:x1]
        if ring.sum() >= 8 and other[y0:y1, x0:x1][ring].mean() > frac:
            out[y0:y1, x0:x1] &= ~piece
    return out


def recolour(img: Image.Image, src: Source, scheme: Scheme, keep: list[list[int]] | None = None) -> Image.Image:
    """`keep` boxes (x0, y0, x1, y1), such as a kit's eye boxes, hold eyes that stay as drawn: inside a box, what the
    eye's dark outline encloses is kept, while the body fill around the eye (reaching the box's edge) is recoloured,
    so a pale body's white eyes stay white without leaving a box of the old colour round them."""
    if scheme.hue is None:
        return img.convert("RGB")
    a = np.asarray(img.convert("RGB"))
    hsv = _hsv(a)
    m = body_mask(img, src)
    for x0, y0, x1, y1 in keep or ():
        # the body fill reaching the box's edge, by the fill itself: on a dark body (mochi-seal) a brightness cut
        # took the whole box for the eye and left a square of the old colour round it
        lab, _ = ndimage.label(m[y0:y1, x0:x1])
        edge = set(np.unique(np.concatenate([lab[0], lab[-1], lab[:, 0], lab[:, -1]]))) - {0}
        m[y0:y1, x0:x1] &= np.isin(lab, list(edge))
    th = scheme.hue / 360 * 255
    out = hsv.copy()
    out[..., 0][m] = th
    rel = hsv[..., 1][m] / max(src.sat, 1) if not src.grey else np.ones(int(m.sum()), np.float32)
    out[..., 1][m] = np.clip(rel * scheme.sat * 255, 0, 255)
    v = hsv[..., 2][m]
    if src.grey:  # tinting a grey fill: keep its shading, and lift a dark one so the new hue shows
        v = v * 0.93 if src.val > 120 else v + (150 - src.val)
    if scheme.lift and len(v):
        v = v * max(1.0, scheme.lift * 255 / max(1.0, float(np.median(v))))
    out[..., 2][m] = np.clip(v * scheme.val, 0, 255)
    rgb = np.asarray(Image.fromarray(out.astype(np.uint8), "HSV").convert("RGB"))
    return Image.fromarray(np.where(m[..., None], rgb, a))  # pixels outside the fill keep their exact colour


def swatches(img: Image.Image, src: Source, scheme: Scheme, n: int = 2) -> list[str]:
    """Hex colours of the recoloured main fill: its mid tone and its shadow tone."""
    r = np.asarray(recolour(img, src, scheme))
    m = body_mask(img, src)
    px = r[m]
    if len(px) == 0:
        return []
    lum = px.mean(1)
    tones = [np.median(px[lum >= np.percentile(lum, 50)], 0), np.median(px[lum <= np.percentile(lum, 30)], 0)][:n]
    return ["#%02x%02x%02x" % tuple(int(c) for c in t) for t in tones]
