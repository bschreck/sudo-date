"""Provider interfaces and registry.

Implements 5:4:10b. Model ids come from `studio/providers.toml`.
"""

from __future__ import annotations

from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Protocol

import tomlkit

from ..recipe import STUDIO_ROOT

PROVIDERS_TOML = STUDIO_ROOT / "providers.toml"


@dataclass(frozen=True)
class ImageRequest:
    element: str
    prompt: str
    negative_prompt: str
    seed: int
    aspect: str = "16x9"
    style_refs: tuple[Path, ...] = ()
    method: str = "generate"  # generate | remix | edit
    base_image: Path | None = None
    image_weight: int | None = None
    mask_png: bytes | None = None
    character_refs: tuple[Path, ...] = ()


@dataclass(frozen=True)
class PlannedCall:
    provider: str
    model: str
    element: str
    est_usd: float
    cache_key: str
    request: Any = field(compare=False, repr=False)


class ImageProvider(Protocol):
    name: str
    model: str

    def estimate(self, req: ImageRequest) -> float: ...
    def generate(self, req: ImageRequest) -> bytes: ...


class MeshProvider(Protocol):
    name: str
    model: str

    def estimate(self, image: Path) -> float: ...
    def image_to_mesh(self, image: Path, seed: int) -> bytes: ...


class RigProvider(Protocol):
    name: str
    model: str

    def estimate(self, mesh: Path) -> float: ...
    def rig(self, mesh: Path) -> bytes: ...


class WorldProvider(Protocol):
    name: str
    model: str

    def estimate(self, image: Path) -> float: ...
    def image_to_world(self, image: Path, seed: int) -> bytes: ...


def config() -> dict[str, Any]:
    return tomlkit.parse(PROVIDERS_TOML.read_text()).unwrap()


def image_provider() -> ImageProvider:
    cfg = config()
    sel = cfg["image"]
    if sel["provider"] == "ideogram":
        from .ideogram import Ideogram

        return Ideogram(cfg["ideogram"], sel)
    raise ValueError(f"unknown image provider {sel['provider']}")
