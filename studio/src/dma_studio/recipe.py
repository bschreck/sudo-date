"""Scene recipe schema, loading, dotted-path access and `studio set`.

Implements 5:4:2, 5:4:2a, 5:4:2b, 5:4:3b, 5:4:4a, 5:4:6a, 5:4:7c, 5:4:7d, 5:4:10a, 5:4:12a.
"""

from __future__ import annotations

import json
from pathlib import Path
from typing import Any, Literal

import tomlkit
from pydantic import BaseModel, ConfigDict, Field, ValidationError, field_validator

from .variants import Variant, check_names

STUDIO_ROOT = Path(__file__).resolve().parents[2]
SCENES_DIR = STUDIO_ROOT / "scenes"
PRESETS_DIR = STUDIO_ROOT / "presets"

Vec3 = tuple[float, float, float]
Color = tuple[float, float, float]


class _Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True)


class Style(_Strict):
    palette: list[str]
    shape_language: str
    materials: list[str]
    negative: list[str] = Field(default_factory=list)
    text: str = Field(default="", description="standing rule for visible text (5:4:4b)")

    def prefix(self) -> str:
        """Text prepended to every generation prompt (5:4:4a)."""
        out = (
            f"{self.shape_language}. Palette: {', '.join(self.palette)}. "
            f"Materials: {', '.join(self.materials)}."
        )
        return f"{out} {self.text}" if self.text else out

    def prop_prefix(self) -> str:
        """Prefix for isolated prop concepts: the look without the setting's materials (5:4:5a)."""
        return f"{self.shape_language}. Palette: {', '.join(self.palette)}."

    def negative_prompt(self) -> str:
        return ", ".join(self.negative)


class TextPanel(_Strict):
    """Real, correctly spelled text painted onto an image region (5:4:4b)."""

    box: tuple[float, float, float, float]
    lines: list[str] = Field(default_factory=list)
    lines_from: list[str] = Field(default_factory=list, description="recipe paths of text lists, concatenated")
    select: list[int] = Field(default_factory=list, description="indices into lines_from")
    abbrev: dict[str, str] = Field(default_factory=dict, description="short forms for a small panel")
    fill: str | None = Field(default=None, description="background hex; None keeps the image underneath")
    color: str = "#f3efe6"
    line_height: float = Field(default=0.026, gt=0, le=0.5, description="as a fraction of image height")
    font: str = "Chalkboard"


class LookOption(_Strict):
    id: str
    label: str
    prompt: str
    # generate: new image; remix: re-imagine `base`; edit: inpaint `mask` boxes of `base`
    method: Literal["generate", "remix", "edit", "overlay"] = "generate"
    base: str | None = Field(default=None, description="option ref, e.g. r1.environment.snowy_twilight")
    image_weight: int | None = Field(default=None, ge=1, le=100)
    mask: list[tuple[float, float, float, float]] = Field(
        default_factory=list, description="edit boxes as image fractions x0, y0, x1, y1"
    )
    style_refs: list[str] = Field(default_factory=list, description="option refs used as style references")
    text_panels: list[TextPanel] = Field(default_factory=list, description="for method overlay (free, local)")
    zoom: list[tuple[float, float, float, float]] = Field(
        default_factory=list, description="boxes shown enlarged on the contact sheet, as image fractions"
    )

    @field_validator("mask", "zoom")
    @classmethod
    def _mask(cls, v: list[tuple[float, float, float, float]]) -> list[tuple[float, float, float, float]]:
        for x0, y0, x1, y1 in v:
            if not (0 <= x0 < x1 <= 1 and 0 <= y0 < y1 <= 1):
                raise ValueError("mask boxes are fractions with x0 < x1 and y0 < y1")
        return v


def panel_lines(recipe: "Recipe", p: TextPanel) -> list[str]:
    if p.lines:
        return p.lines
    src = [line for path in p.lines_from for line in subtree(recipe, path)]
    chosen = [src[i] for i in p.select] if p.select else src
    return [p.abbrev.get(line, line) for line in chosen]


class LookRound(_Strict):
    seed: int = 1
    environment_brief: str = ""
    character_brief: str = ""
    negative: list[str] = Field(default_factory=list, description="extra negative terms for this round")
    environment_options: list[LookOption] = Field(default_factory=list)
    character_options: list[LookOption] = Field(default_factory=list)


class Look(_Strict):
    rounds: dict[str, LookRound]
    chosen: dict[str, str] = Field(default_factory=dict)

    @field_validator("rounds")
    @classmethod
    def _refs(cls, v: dict[str, LookRound]) -> dict[str, LookRound]:
        known = {
            f"{r}.{g}.{o.id}"
            for r, rnd in v.items()
            for g, opts in (("environment", rnd.environment_options), ("characters", rnd.character_options))
            for o in opts
        }
        for rnd in v.values():
            for o in rnd.environment_options + rnd.character_options:
                for ref in ([o.base] if o.base else []) + o.style_refs:
                    if ref not in known:
                        raise ValueError(f"unknown look option ref {ref!r}")
                if o.method != "generate" and not o.base:
                    raise ValueError(f"{o.id}: {o.method} needs a base image")
                if o.method == "edit" and not o.mask:
                    raise ValueError(f"{o.id}: edit needs mask boxes")
                if o.method == "overlay" and not o.text_panels:
                    raise ValueError(f"{o.id}: overlay needs text_panels")
        return v


class Dressing(_Strict):
    """Seeded set dressing (5:4:5a): one density dial, every group toggleable."""

    density: float = Field(default=1.0, ge=0, le=3, description="0 = bare kit, 1 = target-look busy")
    seed: int = 7
    art: bool = True
    banners: bool = True
    wall_shelves: bool = True
    hanging_plants: bool = True
    potted_plants: bool = True
    bar_dressing: bool = True
    book_stacks: bool = True
    clock: bool = True
    snowfall: bool = True
    paintings: list[str] = Field(
        default_factory=list, description="subjects for generated paintings hung in the art galleries (5:4:4b: no lettering)"
    )


class Environment(_Strict):
    source: Literal["kit", "world"] = "kit"
    length: float = Field(gt=2, le=60)
    width: float = Field(gt=2, le=40)
    wall_height: float = Field(gt=1, le=20)
    wall_thickness: float = Field(gt=0.05, le=3)
    vault: Literal["barrel", "flat"] = "barrel"
    rib_spacing: float = Field(gt=0.5, le=20)
    windows: list[float] = Field(default_factory=list, description="x centres on the +y wall")
    window_width: float = Field(gt=0.2, le=6)
    window_sill: float = Field(ge=0, le=5)
    window_height: float = Field(gt=0.3, le=15)
    niches: list[float] = Field(default_factory=list, description="x centres on the -y wall")
    window_mullions: int = Field(default=2, ge=0, le=6, description="vertical mullions per window")
    window_surround: float = Field(default=0.22, ge=0, le=1, description="carved stone frame width, m")
    window_surround_steps: int = Field(default=1, ge=1, le=3, description="stepped orders of the surround, each further out and less deep")
    block_size: float = Field(default=1.0, gt=0.2, le=5, description="stone block size multiplier")
    fixture_style: Literal["brass_dome", "iron_lantern", "glass_globe"] = "brass_dome"
    dressing: Dressing = Field(default_factory=Dressing)
    backdrop: str = Field(default="", description="painted panorama seen through the windows; empty = procedural snowfield and pines")
    backdrop_glow: float = Field(default=0.0, ge=0, le=2, description="brighten and tint the lower half of the backdrop so the windows glow")
    backdrop_glow_color: str = "#ffa894"
    backdrop_lift: float = Field(default=0.0, ge=-10, le=20, description="raise the backdrop panel (m) so its horizon band sits higher in the windows")
    backdrop_saturation: float = Field(default=1.0, gt=0, le=3, description="saturation multiplier for the backdrop")
    backdrop_pines: list[tuple[float, float, float]] = Field(default_factory=list, description="snowy pines in front of the backdrop: (x, metres beyond the wall, height)")
    backdrop_strength: float = Field(default=1.0, gt=0, le=5, description="emission of the backdrop; lower keeps its colours from washing out")
    prompt: str = ""
    seed: int = 1


Finish = Literal[
    "brass", "chrome", "iron", "glass", "polished_wood", "wood", "leather", "velvet", "fabric", "ceramic", "marble", "glow", "hair"
]


class MaterialHint(_Strict):
    """A surface finish for the parts of a generated mesh whose texture colour falls in these ranges (5:4:5c)."""

    finish: Finish
    hue: tuple[float, float] = Field(default=(0.0, 360.0), description="degrees; wraps through 0 when lo > hi")
    sat: tuple[float, float] = (0.0, 1.0)
    val: tuple[float, float] = (0.0, 1.0)
    tint: str | None = Field(default=None, description="hex colour whose hue and saturation replace the texture's in this range")
    value: float = Field(default=1.0, gt=0, le=2, description="brightness multiplier in this range")


class Retouch(_Strict):
    """A painted flaw on a cast candidate's texture, overpainted at assembly (5:4:7j): the texels of the
    faces inside `box` darker than `below` x that patch's median brightness take the patch's light texels."""

    box: tuple[float, float, float, float, float, float] = Field(description="x0, y0, z0, x1, y1, z1 in the candidate file's own frame, metres")
    below: float = Field(default=0.8, gt=0.2, lt=1.0)


class Prop(_Strict):
    kind: str
    prompt: str = ""
    position: Vec3
    rotation_deg: float = 0.0
    scale: float = Field(default=1.0, gt=0)
    size: Vec3 | None = None
    tags: list[Literal["emits", "affordance", "instanced", "library"]] = Field(
        default_factory=list, description="`library` props are not placed; dressing instances their meshes"
    )
    mesh_height: float | None = Field(default=None, gt=0, le=10, description="height a generated mesh is scaled to")
    mesh_tris: int = Field(default=20000, ge=500, le=75000, description="decimation budget for a generated mesh")
    mesh_tier: str | None = Field(default=None, description="image-to-3D tier from providers.toml [mesh.tiers]; unset = default")
    finish: Finish | None = Field(default=None, description="finish for a generated mesh as a whole")
    material_hints: list[MaterialHint] = Field(default_factory=list, description="per-colour-range finishes, later wins")
    mirror: bool = Field(default=False, description="mirror the prop left to right (e.g. which end of the bar is rounded)")
    mesh_fit: Literal["height", "size"] = Field(default="height", description="scale a generated mesh uniformly to mesh_height, or per axis to fill `size` (a long bar, a wide bookcase)")
    trim_above: float | None = Field(default=None, gt=0, lt=1, description="cut a generated mesh above this fraction of its height (e.g. clutter on a mantel)")
    procedural: bool = Field(default=False, description="build from the kit even when a generated mesh is pinned")
    affordance: str | None = None
    text: list[str] = Field(default_factory=list, description="signage lines, authored as real text (5:4:4b)")
    seed: int = 1
    variants: int = Field(default=1, ge=1, le=8)
    pick: int | None = None
    locked: bool = False

    @field_validator("affordance")
    @classmethod
    def _aff(cls, v: str | None) -> str | None:
        if v is not None and not v.replace("_", "").isalnum():
            raise ValueError("affordance must be snake_case")
        return v


class Lighting(_Strict):
    preset: str
    overrides: dict[str, Any] = Field(default_factory=dict)


class Character(_Strict):
    description: str
    position: Vec3
    rotation_deg: float = 0.0
    pose: str = "seated"
    height: float = Field(default=1.1, gt=0.3, le=2.5)
    head_ratio: float = Field(default=0.38, gt=0.1, lt=0.7)
    eye_scale: float = Field(default=1.0, gt=0.2, le=3)
    palette: list[str] = Field(default_factory=lambda: ["#e8a87c"])
    outfit: str = ""
    hair: str = ""
    seed: int = 1
    # Character sheet (5:4:7a): Ideogram character reference cropped from a chosen look option.
    reference: str | None = Field(default=None, description="look option ref, e.g. r2b.characters.elegant_75")
    reference_box: tuple[float, float, float, float] | None = None
    variants: int = Field(default=1, ge=1, le=4)
    pick: int | None = Field(default=None, ge=1)
    # Boxes (fractions of the reference crop) holding other people; inpainted to plain background.
    isolate_mask: list[tuple[float, float, float, float]] = Field(default_factory=list)
    mesh_source: Literal["sheet", "isolated", "front"] = "sheet"
    # Overrides providers.toml's target polycount for this character (5:1:1c caps it).
    mesh_polycount: int | None = Field(default=None, ge=5000, le=75000)
    # Per-colour-range finishes on the generated texture, as for props (5:4:5c): e.g. a glossy `hair` sheen.
    material_hints: list[MaterialHint] = Field(default_factory=list)
    # A look-dev candidate cast into the scene in place of the pinned mesh (5:4:7j):
    # `<line>/<name>` under .cache/candidates/, e.g. "ada_B/B_parts4" for ada_B/B_parts4.blend.
    candidate: str | None = Field(default=None, pattern=r"^[A-Za-z0-9_][A-Za-z0-9_.-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*$")
    # Candidate whose armature and skinned `body` rig a candidate that has none (5:4:7j).
    rig_donor: str | None = Field(default=None, pattern=r"^[A-Za-z0-9_][A-Za-z0-9_.-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*$")
    # Torso and shoulder width and depth scale of a cast candidate, posed on the spine bones (5:4:7j).
    bulk: float = Field(default=1.0, ge=0.6, le=1.4)
    # Torso length (spine bones) and sleeve/arm thickness scales of a cast candidate (5:4:7j).
    torso_length: float = Field(default=1.0, ge=0.7, le=1.3)
    arm_bulk: float = Field(default=1.0, ge=0.6, le=1.4)
    # A cast candidate's `turtleneck` collar: height scale about its hem and girth scale about its axis (5:4:7j).
    collar_height: float = Field(default=1.0, ge=0.8, le=2.0)
    collar_girth: float = Field(default=1.0, ge=0.9, le=1.4)
    # The head mesh's neck is clamped this far (metres) inside that collar, so a turned head can't show through it (5:4:7j).
    collar_tuck: float = Field(default=0.0, ge=0.0, le=0.05)
    # How far (metres) toward the audience a seated cast character's gaze target is cheated; unset, 0.35 (5:4:7j).
    gaze_cheat: float | None = Field(default=None, ge=0.0, le=1.5)
    # Share (0 to 1) of the way a seated cast character's eyes turn, within their sockets, from the head's
    # cheated aim onto the partner's eyes, so the irises meet while the faces stay cheated (5:4:7j).
    eye_aim: float = Field(default=0.0, ge=0.0, le=1.0)
    # Metres toward the audience side (-y) that the eyes' aim point sits in front of the partner's eyes: an
    # eyeline cheat, so irises aimed past the camera axis do not jam into the far eye corners (5:4:7j).
    eye_cheat: float = Field(default=0.0, ge=0.0, le=1.0)
    # Degrees a seated cast character leans toward the table from the lowest spine bone; unset, 12 (5:4:7j).
    lean_deg: float | None = Field(default=None, ge=-5.0, le=25.0)
    # Share of the mug's height at which a `seated_holding_mug` character's palms hold it; unset, 0.25 (5:4:7j).
    grip_up: float | None = Field(default=None, ge=0.0, le=1.0)
    # Painted flaws on a cast candidate's texture, overpainted on the assembled copy (5:4:7j).
    retouch: list[Retouch] = Field(default_factory=list)
    # Named look-dev candidate variants (5:4:7d): every setting a candidate is built from, by candidate name;
    # `line = "B"` a part-based beauty candidate (5:4:7e), `line = "wrap"` a wrapped head (5:4:7k).
    candidates: dict[str, Variant] = Field(default_factory=dict)

    @field_validator("candidates")
    @classmethod
    def _candidate_names(cls, v: dict[str, Any]) -> dict[str, Any]:
        return check_names(v)

    def sheet_text(self) -> str:
        return f"{self.description}. Hair: {self.hair}. Outfit: {self.outfit}."


class Camera(_Strict):
    position: Vec3
    look_at: Vec3
    lens_mm: float = Field(default=35, gt=6, le=300)
    label: str = ""


class Render(_Strict):
    preview_width: int = Field(default=1280, le=1280, ge=160)
    preview_height: int = Field(default=720, le=1280, ge=90)
    preview_samples: int = Field(default=32, ge=1, le=512)
    final_width: int = 2560
    final_height: int = 1440
    final_samples: int = 256


class Budget(_Strict):
    per_run_usd: float = Field(default=10.0, ge=0)
    # Total ledgered spend allowed for the scene; a run that would pass it stops before its first call (5:4:10a).
    scene_usd: float | None = Field(default=None, ge=0)


class Recipe(_Strict):
    scene_id: str
    title: str
    style: Style
    look: Look
    environment: Environment
    props: dict[str, Prop]
    lighting: Lighting
    characters: dict[str, Character]
    cameras: dict[str, Camera]
    render: Render = Render()
    budget: Budget = Budget()

    @field_validator("cameras")
    @classmethod
    def _cams(cls, v: dict[str, Camera]) -> dict[str, Camera]:
        if not v:
            raise ValueError("at least one camera is required")
        return v


class RecipeError(ValueError):
    pass


def scene_dir(scene: str) -> Path:
    return SCENES_DIR / scene


def recipe_path(scene: str) -> Path:
    return scene_dir(scene) / "scene.toml"


def parse(data: dict[str, Any]) -> Recipe:
    try:
        return Recipe.model_validate(data)
    except ValidationError as e:
        raise RecipeError(str(e)) from e


def load_text(text: str) -> Recipe:
    return parse(tomlkit.parse(text).unwrap())


def load(scene: str) -> Recipe:
    return load_text(recipe_path(scene).read_text())


def subtree(recipe: Recipe | dict[str, Any], path: str) -> Any:
    """Plain-data value at a dotted path, e.g. `props.bookshelf_left.prompt`."""
    node: Any = recipe.model_dump(mode="json", by_alias=True) if isinstance(recipe, Recipe) else recipe
    for part in path.split("."):
        if isinstance(node, dict) and part in node:
            node = node[part]
        elif isinstance(node, list) and part.isdigit() and int(part) < len(node):
            node = node[int(part)]
        else:
            raise RecipeError(f"no such recipe path: {path}")
    return node


def _coerce(raw: str) -> Any:
    """Parse a CLI value as a TOML value; bare words become strings."""
    try:
        return tomlkit.parse(f"v = {raw}")["v"].unwrap()
    except Exception:
        return raw


def set_value(text: str, path: str, raw_value: str | Any) -> str:
    """Return the recipe text with one dotted path changed (5:4:2b).

    Comments and formatting elsewhere are preserved; the result is validated,
    and the parent table must exist; a new key is accepted only if the schema
    knows it (or the table is free-form, such as `lighting.overrides`).
    """
    value = _coerce(raw_value) if isinstance(raw_value, str) else raw_value
    doc = tomlkit.parse(text)
    parts = path.split(".")
    node: Any = doc
    for i, part in enumerate(parts[:-1]):
        if part not in node:
            # lighting.overrides is free-form: create nested tables on demand
            if parts[:2] == ["lighting", "overrides"] and i >= 2:
                node[part] = tomlkit.inline_table()
            else:
                raise RecipeError(f"no such recipe path: {path}")
        node = node[part]
    leaf = parts[-1]
    # A key absent from the file may still be a schema field with a default;
    # unknown keys are rejected by validation below (extra="forbid").
    if leaf in node:
        old = node[leaf]
        old_plain = old.unwrap() if hasattr(old, "unwrap") else old
        if isinstance(old_plain, float) and isinstance(value, int) and not isinstance(value, bool):
            value = float(value)
        if isinstance(old_plain, (list, dict)) != isinstance(value, (list, dict)):
            raise RecipeError(f"{path}: expected {type(old_plain).__name__}, got {type(value).__name__}")
    node[leaf] = value
    out = tomlkit.dumps(doc)
    try:
        load_text(out)  # validate before anything is written
    except RecipeError as e:
        raise RecipeError(f"{path}: rejected by the recipe schema: {e}") from e
    return out


def set_in_scene(scene: str, path: str, raw_value: str) -> tuple[Any, Any]:
    p = recipe_path(scene)
    text = p.read_text()
    before = _maybe(load_text(text), path)
    new = set_value(text, path, raw_value)
    p.write_text(new)
    return before, _maybe(load_text(new), path)


def _maybe(r: Recipe, path: str) -> Any:
    try:
        return subtree(r, path)
    except RecipeError:
        return None


def canonical(obj: Any) -> str:
    return json.dumps(obj, sort_keys=True, separators=(",", ":"), ensure_ascii=False)


def load_lighting(recipe: Recipe) -> dict[str, Any]:
    """Resolved lighting: preset file deep-merged with recipe overrides (5:4:6a)."""
    preset_file = PRESETS_DIR / "lighting" / f"{recipe.lighting.preset}.toml"
    if not preset_file.exists():
        raise RecipeError(f"unknown lighting preset: {recipe.lighting.preset}")
    base = tomlkit.parse(preset_file.read_text()).unwrap()
    return _merge(base, recipe.lighting.overrides)


def _merge(a: dict[str, Any], b: dict[str, Any]) -> dict[str, Any]:
    out = dict(a)
    for k, v in b.items():
        out[k] = _merge(out[k], v) if isinstance(v, dict) and isinstance(out.get(k), dict) else v
    return out


def hex_to_rgb(h: str) -> Color:
    h = h.lstrip("#")
    return tuple(int(h[i : i + 2], 16) / 255 for i in (0, 2, 4))  # type: ignore[return-value]
