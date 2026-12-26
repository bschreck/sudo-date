"""Labelled contact sheets (JPEG, under a byte budget).

Implements 5:4:4a, 5:4:8a.
"""

from __future__ import annotations

import io
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

MAX_BYTES = 600 * 1024
BG = (24, 22, 20)
FG = (240, 232, 220)
MUTED = (170, 160, 148)


def _font(size: int) -> ImageFont.ImageFont:
    for name in ("/System/Library/Fonts/Supplemental/Arial Bold.ttf", "/System/Library/Fonts/Helvetica.ttc", "DejaVuSans-Bold.ttf"):
        try:
            return ImageFont.truetype(name, size)
        except OSError:
            continue
    return ImageFont.load_default(size)


def placeholder(size: tuple[int, int], text: str) -> Image.Image:
    im = Image.new("RGB", size, (48, 44, 40))
    d = ImageDraw.Draw(im)
    f = _font(max(14, size[1] // 14))
    w = d.textlength(text, font=f)
    d.text(((size[0] - w) / 2, size[1] / 2 - f.size / 2), text, fill=MUTED, font=f)
    return im


def sheet(
    panels: list[tuple[str, Image.Image]],
    title: str,
    subtitle: str,
    out: Path,
    cols: int = 2,
    cell_w: int = 760,
    max_bytes: int = MAX_BYTES,
) -> Path:
    """Grid of labelled panels with a header; saved as JPEG under `max_bytes`."""
    aspect = panels[0][1].height / panels[0][1].width
    cell_h = int(cell_w * aspect)
    pad, label_h, head_h = 16, 40, 78
    rows = (len(panels) + cols - 1) // cols
    W = pad + cols * (cell_w + pad)
    H = head_h + rows * (cell_h + label_h + pad) + pad
    im = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(im)
    d.text((pad, 14), title, fill=FG, font=_font(30))
    d.text((pad, 50), subtitle, fill=MUTED, font=_font(17))
    lf = _font(20)
    for i, (label, p) in enumerate(panels):
        r, c = divmod(i, cols)
        x = pad + c * (cell_w + pad)
        y = head_h + r * (cell_h + label_h + pad)
        im.paste(_fit(p, (cell_w, cell_h)), (x, y))
        d.text((x + 2, y + cell_h + 8), label, fill=FG, font=lf)
    return save_jpeg(im, out, max_bytes)


def _fit(p: Image.Image, size: tuple[int, int]) -> Image.Image:
    p = p.convert("RGB")
    scale = max(size[0] / p.width, size[1] / p.height)
    q = p.resize((round(p.width * scale), round(p.height * scale)), Image.LANCZOS)
    l, t = (q.width - size[0]) // 2, (q.height - size[1]) // 2
    return q.crop((l, t, l + size[0], t + size[1]))


def save_jpeg(im: Image.Image, out: Path, max_bytes: int = MAX_BYTES) -> Path:
    out.parent.mkdir(parents=True, exist_ok=True)
    while True:
        for q in (88, 82, 76, 70, 62, 55):
            buf = io.BytesIO()
            im.save(buf, "JPEG", quality=q, optimize=True, progressive=True)
            if buf.tell() <= max_bytes:
                out.write_bytes(buf.getvalue())
                return out
        im = im.resize((int(im.width * 0.85), int(im.height * 0.85)), Image.LANCZOS)
