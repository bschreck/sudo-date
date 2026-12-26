"""fal adapters: image-to-3D (with optional auto-rig) through the fal queue API.

Implements 5:4:10b, 5:4:10c. Local images are sent as base64 data URIs, which
the configured models accept; results are downloaded and kept only in the cache.
"""

from __future__ import annotations

import base64
import time
from pathlib import Path
from typing import Any

import httpx

from .secrets import secret


def data_uri(path: Path) -> str:
    mime = "image/png" if path.suffix.lower() == ".png" else "image/jpeg"
    return f"data:{mime};base64,{base64.b64encode(path.read_bytes()).decode()}"


class FalQueue:
    def __init__(self, cfg: dict[str, Any]):
        self.cfg = cfg

    def run(self, model: str, payload: dict[str, Any], timeout_s: float = 1800) -> dict[str, Any]:
        key = secret(self.cfg["secret"], self.cfg["gcp_project"])
        headers = {"Authorization": f"Key {key}"}
        with httpx.Client(timeout=120) as c:
            r = c.post(f"{self.cfg['queue']}/{model}", headers=headers, json=payload)
            if r.status_code >= 300:
                raise RuntimeError(f"fal submit {model} HTTP {r.status_code}: {r.text[:300]}")
            sub = r.json()
            t0 = time.monotonic()
            while True:
                st = c.get(sub["status_url"], headers=headers).json()
                if st.get("status") == "COMPLETED":
                    break
                if time.monotonic() - t0 > timeout_s:
                    raise RuntimeError(f"fal {model} timed out after {timeout_s:.0f}s (request {sub['request_id']})")
                time.sleep(5)
            res = c.get(sub["response_url"], headers=headers)
            if res.status_code >= 300:
                raise RuntimeError(f"fal result {model} HTTP {res.status_code}: {res.text[:500]}")
            return res.json()

    @staticmethod
    def download(url: str) -> bytes:
        with httpx.Client(timeout=300, follow_redirects=True) as c:
            r = c.get(url)
            r.raise_for_status()
            return r.content


class FalCharacterMesh:
    """Image-to-3D with A-pose and auto-rigging in one call (5:4:7a)."""

    name = "fal"

    def __init__(self, fal_cfg: dict[str, Any], sel: dict[str, Any]):
        self.q = FalQueue(fal_cfg)
        self.model = sel["model"]
        self.sel = sel

    def estimate(self, _: Path | None = None) -> float:
        return float(self.sel["usd_per_call"]) + float(self.sel.get("usd_rigging", 0))

    def image_to_rigged(self, image: Path, height_m: float, seed: int, polycount: int | None = None) -> dict[str, bytes]:
        payload = {
            "image_url": data_uri(image),
            "should_texture": True,
            "enable_pbr": False,
            "pose_mode": "a-pose",
            "topology": "triangle",
            "target_polycount": int(polycount or self.sel.get("target_polycount", 30000)),
            "symmetry_mode": "auto",
            "should_remesh": True,
            "enable_rigging": True,
            "rigging_height_meters": height_m,
            "include_fingers": True,
            "enable_safety_checker": True,
        }
        out = self.q.run(self.model, payload)
        files = {}
        for k in ("model_glb", "rigged_character_glb"):
            v = out.get(k)
            if isinstance(v, dict) and v.get("url"):
                files[k] = self.q.download(v["url"])
        if "rigged_character_glb" not in files:
            raise RuntimeError(f"fal {self.model}: no rigged_character_glb in result (keys: {sorted(out)})")
        files["result.json"] = _strip_urls(out)
        return files


def _strip_urls(out: dict[str, Any]) -> bytes:
    import json

    return json.dumps(out, indent=1, sort_keys=True, default=str).encode()


class FalMesh:
    """Prop image-to-3D (5:4:5a); used once the prop concepts exist."""

    name = "fal"

    def __init__(self, fal_cfg: dict[str, Any], sel: dict[str, Any]):
        self.q = FalQueue(fal_cfg)
        self.model = sel["model"]
        self.sel = sel

    def estimate(self, _: Path | None = None) -> float:
        return float(self.sel["usd_per_call"])

    def image_to_mesh(self, image: Path, seed: int) -> dict[str, bytes]:
        """All files of the generated model by file name: a GLB, or an OBJ with its MTL and textures."""
        if "meshy" in self.model:
            args = {"image_url": data_uri(image), "should_texture": True, "enable_pbr": True,
                    "target_polycount": int(self.sel.get("target_polycount", 30000))}
        else:
            args = {"input_image_url": data_uri(image), "enable_pbr": True}
        out = self.q.run(self.model, args)
        urls = out.get("model_urls") or {}
        glb = (urls.get("glb") or {}).get("url")
        if not glb and isinstance(out.get("model_glb"), dict):
            data = self.q.download(out["model_glb"]["url"])
            if data[:4] == b"glTF":
                return {"model.glb": data}
        if glb:
            return {"model.glb": self.q.download(glb)}
        files: dict[str, bytes] = {}
        for k, v in urls.items():
            if isinstance(v, dict) and v.get("url"):
                name = Path(v.get("file_name") or f"{k}.{k}").name
                files[name] = self.q.download(v["url"])
        if not any(n.endswith((".glb", ".obj")) for n in files):
            raise RuntimeError(f"fal {self.model}: no GLB or OBJ in result ({sorted(urls)})")
        return files
