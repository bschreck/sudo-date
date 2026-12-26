"""Implements 13:3:1d, 13:14:10p — synthetic kit drawings (no paid calls, no art): the kit tests' and the parity
harness's fixed measuring inputs.
"""

from __future__ import annotations

from PIL import Image, ImageDraw

W, H = 1200, 1600
BG = (246, 243, 236)
INK = (40, 39, 40)
SKIN = (238, 196, 170)
COAT = (70, 110, 150)


def drawing(seg: bool = False, sip: bool = False, eyes_white: bool = True, shift=(0, 0), braids: bool = False) -> Image.Image:
    im = Image.new("RGB", (W, H), BG)
    d = ImageDraw.Draw(im)
    ox, oy = shift
    o = lambda *p: [v + (ox if i % 2 == 0 else oy) for i, v in enumerate(p)]
    d.rectangle([0, 1200, W, H], fill=(0, 255, 0))  # the green table band
    d.rounded_rectangle(o(330, 700, 870, 1260), 60, fill=COAT, outline=INK, width=10)  # torso, behind the band
    d.rectangle(o(520, 640, 680, 720), fill=SKIN, outline=INK, width=8)  # neck
    head = (360, 180, 840, 700)
    d.ellipse(o(*head), fill=(255, 0, 255) if seg else SKIN, outline=None if seg else INK, width=10)
    d.ellipse(o(360, 150, 840, 380), fill=(255, 0, 255) if seg else (120, 70, 40))  # hair
    if braids:  # long braids from the temples to the waist, painted as head by the segmentation
        for x in (340, 800):
            d.rectangle(o(x, 300, x + 60, 1150), fill=(255, 0, 255) if seg else (120, 70, 40))
    for x in (470, 640):
        if seg:
            d.ellipse(o(x, 400, x + 90, 470), fill=(0, 255, 255))
            d.rectangle(o(x, 350, x + 90, 368), fill=(0, 0, 255))
        else:
            d.ellipse(o(x, 400, x + 90, 470), fill=(252, 252, 250) if eyes_white else SKIN, outline=INK, width=6)
            d.ellipse(o(x + 30, 418, x + 62, 452), fill=INK)
            d.rectangle(o(x, 350, x + 90, 368), fill=INK)
    if seg:
        d.rectangle(o(545, 575, 655, 605), fill=(255, 0, 0))
    else:
        d.line(o(550, 590, 650, 590), fill=INK, width=10)
    d.rounded_rectangle(o(840, 1120, 940, 1230), 12, fill=(240, 232, 214), outline=INK, width=8)  # mug
    if sip:
        d.rounded_rectangle(o(560, 520, 720, 700), 20, fill=(240, 232, 214), outline=INK, width=8)
        d.ellipse(o(700, 560, 820, 700), fill=SKIN, outline=INK, width=8)
    return im
