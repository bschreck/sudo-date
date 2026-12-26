"""Implements 13:3:1d, 13:3:1e, 13:3:3a, 13:3:3b — a kit as a renderer rig for slot 0 (left, facing right) or slot 1 (right, mirrored).

The kit is placed so its head is as tall on screen as the built-in rig's of that slot and centred where that rig's
head is; its features join `take3.FEATURES` under a name of their own.
"""

from __future__ import annotations

import hashlib
import json
from pathlib import Path

from PIL import Image

from ..styletest import take2 as T
from ..styletest import take3 as K

SLOTS = ("ada", "bram")  # the renderer's slot names: 0 left facing right, 1 right facing left


def _ref(slot: int) -> T.CharCfg:
    return T.ADA if slot == 0 else T.BRAM


def _eye_to_chin(eyes, chin) -> float:
    eye_y = sum((b[1] + b[3]) / 2 for b in eyes) / len(eyes)
    return float(chin[1]) - eye_y


def _head_extent(poly) -> tuple[float, float, float]:
    xs = [p[0] for p in poly]
    ys = [p[1] for p in poly]
    return (min(xs) + max(xs)) / 2, min(ys), max(ys)


def mirror(kit: dict) -> dict:
    """The kit flipped left to right: every x becomes w - 1 - x (boxes keep x0 < x1)."""
    w = kit["size"][0]
    fx = lambda x: w - 1 - x
    pt = lambda p: [fx(p[0]), p[1]]
    box = lambda b: [w - b[2], b[1], w - b[0], b[3]]
    f = kit["features"]
    m, b = kit["band"]
    out = dict(kit)
    out["facing"] = "left" if kit["facing"] == "right" else "right"
    out["band"] = [-m, m * (w - 1) + b]
    out["head_cut"] = [pt(p) for p in kit["head_cut"]]
    out["head_box"] = box(kit["head_box"])
    out["nb_chin"] = pt(kit["nb_chin"])
    out["sip_front"] = [pt(p) for p in kit["sip_front"]] if kit.get("sip_front") else None
    out["features"] = {**f, "eyes": sorted((box(e) for e in f["eyes"]), key=lambda e: e[0]),
                       "brows": sorted((box(e) for e in f["brows"]), key=lambda e: e[0]),
                       "mouth_erase": box(f["mouth_erase"]), "mouth": pt(f["mouth"]), "skin": pt(f["skin"])}
    if f.get("mouth_poly") is not None:
        out["features"]["mouth_poly"] = [pt(p) for p in f["mouth_poly"]]
    return out


def prepare(kit_dir: Path, slot: int, cache: Path) -> tuple[Path, dict]:
    """(folder of drawings, kit dict) facing the right way for `slot`; slot 1 gets mirrored copies in `cache`."""
    kit = json.loads((kit_dir / "kit.json").read_text())
    want = "right" if slot == 0 else "left"
    if kit["facing"] == want:
        return kit_dir, kit
    # keyed on the content, not the folder: a kit uploaded again with new drawings and the same kit.json had kept
    # serving the old mirrored drawings (13:3:3a)
    hs = hashlib.sha1((kit_dir / "kit.json").read_bytes())
    for name in sorted(set(kit["poses"].values())):
        hs.update(name.encode() + b"\0" + (kit_dir / f"{name}.png").read_bytes())
    tag = hs.hexdigest()[:16]
    out = cache / f"mirror_{tag}"
    if not (out / "kit.json").exists():
        # written whole in a folder of its own and then renamed into place, so parallel renders (the launch matrix's
        # workers all mirror the same partner) never read a drawing another worker is still writing
        import os
        import shutil
        import tempfile

        cache.mkdir(parents=True, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix=f".{out.name}.", dir=cache))
        for name in set(kit["poses"].values()):
            Image.open(kit_dir / f"{name}.png").transpose(Image.FLIP_LEFT_RIGHT).save(tmp / f"{name}.png")
        (tmp / "kit.json").write_text(json.dumps(mirror(kit), indent=1))
        try:
            os.rename(tmp, out)
        except OSError:  # another worker got there first (or an old partial folder is in the way)
            if not (out / "kit.json").exists():
                shutil.rmtree(out, ignore_errors=True)
                os.rename(tmp, out)
            else:
                shutil.rmtree(tmp, ignore_errors=True)
    return out, json.loads((out / "kit.json").read_text())


def crown_y(kit_dir: Path, kit: dict) -> int:
    """The top of the character in its rest drawing (ears, horns, hats or antennae included), in drawing px: the
    kit's own `crown_y` when it carries one, else the first row of the largest character region (13:3:3b)."""
    if kit.get("crown_y") is not None:
        return int(kit["crown_y"])
    top = figure_top(kit_dir / f"{kit['poses']['rest']}.png")
    return int(kit["head_box"][1]) if top is None else top


def figure_top(drawing: Path) -> int | None:
    """The first row of the largest character region of a drawing, the one crown measure for the size band: the kit
    builder stores it as the kit's `crown_y` (13:3:2d) and kits without it are measured here (13:3:3b)."""
    import numpy as np
    from scipy import ndimage

    char, _ = T._alpha(np.asarray(Image.open(drawing).convert("RGB")))
    lab, n = ndimage.label(char)
    if n:  # the figure itself: a stray dot above it (spirit-ghost's, spirit-ember's) is not its crown
        char = lab == np.argmax(np.bincount(lab.ravel())[1:]) + 1
    rows = np.nonzero(char.sum(1) > 6)[0]
    return int(rows[0]) if len(rows) else None


def char_cfg(kit: dict, slot: int, name: str, crown: float | None = None) -> T.CharCfg:
    ref = _ref(slot)
    rcx, ry0, ry1 = _head_extent(ref.head_cut)
    screen_cx = ref.x_at[1] + (rcx - ref.x_at[0]) * ref.scale
    x0, y0, x1, y1 = kit["head_box"]
    # Size by eye line to chin, matched to the built-in rig's own (13:3:1d): hair above (a bun, or none on a shaved
    # head) and below the chin (long braids) would otherwise make one character much larger than the other.
    scale = _eye_to_chin(K.FEATURES[ref.name]["eyes"], ref.nb_chin) * ref.scale / max(
        1.0, _eye_to_chin(kit["features"]["eyes"], kit["nb_chin"]))
    if kit.get("size_band"):
        # A kit may carry a band for its crown-to-table height on screen (13:3:2d): short faces on round bodies would
        # otherwise come out anywhere from tiny to towering when sized by eye line to chin alone.
        lo, hi = kit["size_band"]
        m, b = kit["band"]
        # crown to table, in drawing px: on some kits the head box's top is only the face (plush-horns' horns and
        # fleece rise far above it), so the drawing's own crown is used when it is known (13:3:3b)
        span = m * (x0 + x1) / 2 + b - min(y0, crown if crown is not None else y0)
        if span > 0:
            scale = min(max(scale, lo / span), hi / span)
    if kit.get("scale_band"):
        # and a band for the scale itself (13:3:2d): the mugs and hands of all the drawings are drawn about the same
        # size, so a squat figure scaled up to the height band would hold a mug far larger than its partner's
        slo, shi = kit["scale_band"]
        scale = min(max(scale, slo), shi)
    return T.CharCfg(name=name, poses=dict(kit["poses"]), concept_chin=(0, 0), nb_chin=tuple(kit["nb_chin"]),
                     head_cut=[tuple(p) for p in kit["head_cut"]], scale=scale, band_to=ref.band_to,
                     x_at=((x0 + x1) / 2, screen_cx), head_poly_concept=[],
                     sip_front=[tuple(p) for p in kit["sip_front"]] if kit.get("sip_front") else None)


def rig(kit_dir: Path, slot: int, cache: Path) -> tuple[T.Rig, tuple]:
    """(rig, (head, face)) for the renderer."""
    d, kit = prepare(kit_dir, slot, cache)
    name = f"kit{slot}_{hashlib.sha1(str(d).encode()).hexdigest()[:8]}"
    f = kit["features"]
    K.FEATURES[name] = {"eyes": [tuple(e) for e in f["eyes"]], "brows": [tuple(b) for b in f["brows"]],
                        "mouth_erase": tuple(f["mouth_erase"]), "mouth": tuple(f["mouth"]), "mouth_w": f["mouth_w"],
                        "skin": tuple(f["skin"]), "lash": bool(f.get("lash")), "mouth_poly": f.get("mouth_poly")}
    cfg = char_cfg(kit, slot, name, crown_y(d, kit) if kit.get("size_band") else None)
    return T.make_rig(d, cfg), K.build_head(d, cfg)


def can_sip(kit_dir: Path) -> bool:
    kit = json.loads((kit_dir / "kit.json").read_text())
    return "sip" in kit["poses"] and bool(kit.get("sip_front"))
