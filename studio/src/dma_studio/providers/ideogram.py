"""Ideogram image adapter: generate, remix, and edit (inpaint).

Implements 5:4:10b, 5:4:10c.
"""

from __future__ import annotations

from typing import Any

import httpx

from . import ImageRequest
from .secrets import secret


class Ideogram:
    name = "ideogram"

    def __init__(self, cfg: dict[str, Any], sel: dict[str, Any]):
        self.cfg = cfg
        self.model = sel["model"]
        self.speed = sel.get("rendering_speed", "DEFAULT")

    def estimate(self, req: ImageRequest) -> float:
        table = "usd_per_image_character_ref" if req.character_refs else "usd_per_image"
        return float(self.cfg[table][self.speed])

    def generate(self, req: ImageRequest) -> bytes:
        key = secret(self.cfg["secret"], self.cfg["gcp_project"])
        fields: dict[str, str] = {
            "prompt": req.prompt,
            "seed": str(req.seed),
            "rendering_speed": self.speed,
            # character reference accepts only AUTO, REALISTIC or FICTION
            "style_type": self.cfg.get("style_type_character_ref", "FICTION") if req.character_refs else self.cfg.get("style_type", "GENERAL"),
            "magic_prompt": "OFF",
            "num_images": "1",
        }
        if req.method != "edit":
            fields["negative_prompt"] = req.negative_prompt
            fields["aspect_ratio"] = req.aspect
        if req.method == "remix" and req.image_weight is not None:
            fields["image_weight"] = str(req.image_weight)
        # multipart/form-data even without files: plain fields as (None, value) parts
        files: list[tuple[str, tuple]] = [(k, (None, v)) for k, v in fields.items()]
        if req.method in ("remix", "edit"):
            assert req.base_image is not None
            files.append(("image", ("image.png", req.base_image.read_bytes(), "image/png")))
        if req.method == "edit":
            assert req.mask_png is not None
            files.append(("mask", ("mask.png", req.mask_png, "image/png")))
        files += [("style_reference_images", (p.name, p.read_bytes(), "image/png")) for p in req.style_refs]
        files += [("character_reference_images", (p.name, p.read_bytes(), "image/png")) for p in req.character_refs]
        url = self.cfg["endpoints"][req.method]
        with httpx.Client(timeout=240) as client:
            r = client.post(url, headers={"Api-Key": key}, files=files)
            if r.status_code != 200:
                raise RuntimeError(f"ideogram {req.method} HTTP {r.status_code}: {r.text[:300]}")
            item = r.json()["data"][0]
            if not item.get("url"):
                raise RuntimeError(f"ideogram returned no image for {req.element} (is_image_safe={item.get('is_image_safe')})")
            img = client.get(item["url"])
            img.raise_for_status()
            return img.content
