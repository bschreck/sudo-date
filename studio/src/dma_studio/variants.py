"""Named character candidate variants in the recipe: `characters.<id>.candidates.<name>`.

Implements 5:4:2a, 5:4:7d, 5:4:7e, 5:4:7i, 5:4:7k, 5:4:15g (the ARKit rig settings, `Arkit`). Every tunable of a look-dev candidate is a recipe value (one
`studio set` each); a variant is tagged by its candidate line (`B`: the part-based beauty track, saved under
`.cache/candidates/<id>_B/`, Bram's with `builder = "bram"` for his own builder; `wrap`: the animation track's wrapped head, under `<id>_wrap/`). The sprint builders
resolve a variant to the plain settings dict they always took: a beauty variant gives exactly the keys written in
the recipe (tuples where the schema has tuples), so its `assemble` cache key is unchanged; a wrap variant is
`WRAP_DEFAULTS` overlaid with its `wrap` table (top-level keys replace whole values, as the builder's
`--set` overrides always did). Unknown keys are rejected by the schema.

A built candidate is immutable (5:4:7d): `studio set` refuses its values (set_guard) unless forced, `studio
character copy` starts a new candidate from its variant (copy_text), every build saves a record beside the file
(`<name>.json`), and `studio check` warns when a variant no longer matches what its file was built from (drift);
a `legacy` variant (built by code that has since moved on) is never rebuilt and not checked.
"""

from __future__ import annotations

import json
import re
from pathlib import Path
from typing import Annotated, Any, Literal

from pydantic import BaseModel, ConfigDict, Discriminator, Field, Tag, field_validator

# A number kept as written (an int stays an int, so the canonical JSON and the cache key do not change).
Num = int | float
Pair = tuple[Num, Num]
Triple = tuple[Num, Num, Num]
Quad = tuple[Num, Num, Num, Num]
CANDIDATE_REF = r"^[A-Za-z0-9_][A-Za-z0-9_.-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*$"
CANDIDATE_NAME = r"^[A-Za-z0-9_][A-Za-z0-9_-]*$"  # a bare TOML key and one dotted-path part


class _Strict(BaseModel):
    model_config = ConfigDict(extra="forbid", frozen=True)


# ------------------------------------------------------------------ beauty track (sprint B, 5:4:7e)


class Groom(_Strict):
    """Procedural hair curves (`blender_parts.groom`, over its GROOM defaults; `colour = "target"` samples the 2D target)."""

    guides: int | None = None
    children: int | None = None
    seed: int | None = None
    part_az_deg: Num | None = None
    depth: Pair | None = None
    wave_len: Pair | None = None
    wave_amp: Pair | None = None
    wave_coherence: Num | None = None
    clump_spread: Num | None = None
    clump: Num | None = None
    frizz: Num | None = None
    radius: Pair | None = None
    melanin: Pair | None = None
    redness: Num | None = None
    roughness: Num | None = None
    radial_roughness: Num | None = None
    colour: str | None = None
    colour_gain: Num | None = None
    random_colour: Num | None = None
    volume_scale: Num | Triple | None = None
    forehead_lift: Num | None = None
    hairline_raise: Num | None = None
    end_dz: Num | None = None
    max_end: Num | None = None
    tip_curl: Pair | None = None
    curl_low_only: bool | None = None
    smooth: int | None = None
    root_keep: Num | None = None
    fallback: Literal["neighbour", "shell"] | None = None
    fallback_lift: Pair | None = None


class Strands(_Strict):
    """Short strand hairs along an arc of the head (`blender_parts.brows`): the brows, or the upper lash line."""

    arc: str | None = None
    thick: Num | None = None
    per_mm: Num | None = None
    len: Num | None = None
    arch: Num | None = None
    up: Num | None = None
    out: Num | None = None
    forward: Num | None = None
    free: bool | None = None
    soft: Num | None = None
    soft_pow: Num | None = None
    taper: Num | None = None
    radius: Pair | None = None
    melanin: Pair | None = None
    redness: Num | None = None
    colour: str | None = None
    colour_gain: Num | None = None
    roughness: Num | None = None
    seed: int | None = None


class Turtleneck(_Strict):
    bottom: Num | None = None
    top: Num | None = None
    ease: Num | None = None
    flare_r: Num | None = None
    flare_pow: Num | None = None
    rib: Num | None = None
    ribs: int | None = None
    fold: Num | None = None
    roll: Num | None = None
    roll_at: Num | None = None
    roll_w: Num | None = None
    colour_scale: Num | None = None


class SmileRest(_Strict):
    bake: bool | None = None
    value: Num | None = None
    lift: Num | None = None
    back: Num | None = None
    out: Num | None = None
    cheek: Num | None = None
    sigma: Num | None = None


class Blush(_Strict):
    strength: Num | None = None
    colour: str | None = None
    sigma: Num | None = None


class Scalp(_Strict):
    strength: Num | None = None
    colour: str | None = None
    edge: Num | None = None
    raise_: Num | None = Field(default=None, alias="raise")
    no_sss: bool | None = None

    model_config = ConfigDict(extra="forbid", frozen=True, populate_by_name=True)


class BrowErase(_Strict):
    strength: Num | None = None
    keep: Num | None = None
    grow: Num | None = None
    skin_pct: Num | None = None
    skin_box: Quad | None = None
    skin_from_texture: bool | None = None
    tone: str | None = None
    tone_strength: Num | None = None


class Fleece(_Strict):
    sat: Num | None = None
    val: Num | None = None
    scale: Num | None = None
    depth: Num | None = None


class CuffPaint(_Strict):
    boxes: list[Quad] | None = None
    val: Num | None = None
    sat: Num | None = None
    face_filter: bool | None = None


class Eyes(_Strict):
    """Overrides of the kit's eyes (charshade.prepare); the centres come from the head's measured irises."""

    iris_color: str | None = None
    iris_frac: Num | None = None
    pupil_frac: Num | None = None
    look: Triple | None = None
    radius: Num | None = None


class BodyHint(_Strict):
    """A shading kind for the body's texture colours in these HSV ranges (charshade.skin_hair_cloth)."""

    name: str
    kind: str
    hue: Pair
    sat: Pair
    val: Pair
    region: str


# A masked target sample: pixel box (x0, y0, x1, y1), hue degrees, saturation and value ranges, percentile.
MaskedSample = tuple[Quad, Pair, Pair, Pair, Num]


class PartsVariant(_Strict):
    """A part-based beauty candidate (5:4:7e): saved as `.cache/candidates/<id>_B/<name>.blend`."""

    line: Literal["B"]
    # saved by code that has since moved on: kept for the record, never rebuilt (copy it to start from its settings)
    legacy: bool = False
    body: Literal["rodin", "baseline"]
    head_v: int
    head_variant: int | None = None
    front: int | None = None
    hair: Literal["curves", "mesh"] | None = None
    kit: bool | None = None
    cut: Pair | None = None
    cut_z: Num | None = None
    chin_z: Num
    # "target": every colour sampled from the 2D target's pixels (resolved to None for the builder)
    palette: dict[str, str] | Literal["target"] | None = None
    palette_masked: bool | dict[str, MaskedSample] | None = None
    eyes: Eyes | None = None
    iris_adjust: Pair | None = None
    body_hints: list[BodyHint] | None = None
    delight: Num | None = None
    mouth_cut: bool | None = None
    collar_clear: Pair | None = None
    front_clear: Triple | None = None
    pale_clear: Quad | None = None
    keep_front: Num | None = None
    rim_flatten: Triple | None = None
    turtleneck: Turtleneck | None = None
    smile_rest: SmileRest | None = None
    brows: Strands | None = None
    lashes: Strands | None = None
    brow_erase: BrowErase | None = None
    blush: Blush | None = None
    scalp: Scalp | None = None
    fleece: Fleece | None = None
    cuff_paint: CuffPaint | None = None
    groom: Groom | None = None

    def settings(self) -> dict[str, Any]:
        """The builder's settings dict: exactly the keys written in the recipe."""
        out = self.model_dump(exclude_unset=True, exclude={"line", "legacy"}, by_alias=True)
        if out.get("palette") == "target":
            out["palette"] = None
        return out


# ------------------------------------------------------------------ animation track (head wrap, 5:4:7k)

# The wrap's defaults (formerly blender_wrap.DEFAULTS); a wrap variant's `wrap` table overrides them key by key.
WRAP_DEFAULTS: dict[str, Any] = {
    "rest_seal": 0.35,  # MPFB's lips part a little once wrapped and subdivided: this much mouth-compression is in the rest shape
    "rest_smile": 1.0,  # value of the rest_smile key in the saved candidate (its resting expression)
    "source_smiles": False,  # the sculpt already rests in a closed-mouth smile: add `neutral`, rest_smile rests at 0
    "tps_reg": 2e-5,
    "wrap_iters": 6,
    "neck_keep": 0.97,  # fraction of the sculpt's chin-to-neck-end length the wrapped neck keeps
    "eye_keep": (0.0015, 0.005, 1.12),  # lid margins keep the warp within 1.5 mm of the sculpt's lid line (fully wrapped by 5 mm), and on the eyeball out to 1.12 r
    "mouth_keep": (0.0015, 0.009),  # metres from lips / mouth interior where the wrap starts and is full
    "nose_keep": (0.003, 0.012),  # metres from the nostril cavities where the wrap starts and is full
    "lid_iters": 2,  # extra warp passes that move the lid landmarks by the measured opening error
    "lid_gain": 1.0,
    "lid_extra_deg": (8.0, 3.0),  # upper lids this much lower, lower lids this much higher than the sculpt's measure
    # blink: the lids turned about the eyeball (see blender_wrap.sweep_blink); closed on a downward arc, the drawn
    # lash line a little wider; past the outer corner the turn fades out wider and is smoothed (no bunched fold)
    "blink_sweep": {"close": (0.15, 0.2), "up_band": (0.06, 0.8), "lo_band": (0.03, 0.4), "lift": 0.0008, "tint": (0.25, 0.75), "smooth": 8,
                    "out_fade": (0.05, 0.5), "corner_smooth": 20, "corner_relax": 10, "inner_relax": 20, "lo_fade": (0.25, 0.35),
                    "arc": 0.08, "lash_w": 0.07, "overlap": 0.08},
    "lid_tone": 1.0,  # the closed lid's colour (filled in from the skin around it) times this
    "delta_gain": (0.7, 1.4),  # the warp's local stretch applied to face-unit motion is clamped to this (x its scale)
    "normal_zmin": 0.6,  # baked tangent normals are tilted back to at least this z
    "bag_keep_rings": 0,  # face rings of MPFB's mouth bag kept behind the lips (the rest is removed)
    "corner_hold": (0.002, 0.016, 0.12),  # opening visemes move the mouth corners only this fraction (full by 16 mm)
    # ... held further in on A (opened as far as the tails' tips, its corner ran on past the lip colour as a dark wedge)
    # keys whose remaining folds are relaxed out (A, E, F at the corners; O beside them, where a fold showed its
    # back as a sharp dark spot on the cheek and a notch at the corner)
    "unfold_relax_keys": ["viseme_A", "viseme_E", "viseme_F", "viseme_O"],
    # O's lip-parting units held at the corners (rest positions; full past 30 mm): parted there, the corners ran on
    # past the pucker as an open slit, a thin dark spike showing the corner pocket's inside
    "part_hold_by_key": {"viseme_O": (0.010, 0.030, 0.0)},
    "part_units": ["expr_mouth-open", "expr_mouth-depression", "expr_mouth-elevation"],
    "corner_hold_by_key": {"viseme_A": (0.010, 0.030, 0.0)},
    "tongue_glow": 0.25,  # the tongue's own faint emission (deep in the mouth's shade it read black, not pink)
    "corner_hold_keys": ["viseme_A", "viseme_E", "viseme_F"],
    "corner_smooth_keys": ["viseme_O", "neutral"],
    "corner_smooth": 12,  # laplacian passes over the motion around the mouth corners on those keys
    "corner_relax_keys": ["viseme_A", "viseme_E", "viseme_F"],
    "corner_relax": 40,  # laplacian passes over the surface around the corners on those keys (no flaps)
    "seam_fall": (0.012, 0.03),  # kit_seam_flat: full within 12 mm above or below the lips' meeting line, none past 30 mm
    "tail_cover": (0.68, 1.3),  # O covers the smile's painted tails and creases from ~0.8 to ~1.45 mouth half-widths out
    "corner_in_fall": (0.008, 0.06),  # kit corner units: full within 8 mm of the lips, none past 60 mm
    "teeth_rgb": (0.44, 0.4, 0.34),  # soft off-white
    # O parts the teeth (the upper up behind the upper lip, the lower down) so the tongue shows in the pucker
    "part_offsets": {"viseme_O": {"teeth_upper": (0.0, 0.0, 0.007), "teeth_lower": (0.0, 0.0, -0.004), "tongue": (0.0, -0.02, 0.005)}},
    "open_tail_cover": 1.0,  # the opened visemes (corner_relax_keys) cover the tails too (their corners unfolded the paint)
    "unfold_reach": 0.02,  # composites are unfolded within this distance of the lips
    "neutral_tail_cover": 0.8,  # neutral covers the smile's painted tails and creases this much (O fully)
    "open_unfold_reach": 0.04,  # ... and this far on the opened visemes (A, E, F)
    "unfold_iters": 300,
    "narrow_relax": 40,  # laplacian passes over the surface of the tails and creases on those keys
    "narrow_unfold_reach": 0.05,  # ... and this far on keys that narrow the mouth (kit_mouth_narrow)
    "lip_tail": 0.2,  # lip colour this far (of skin -> lip red) still counts as lip when connected to the lips (smile tails)
    "bake_size": 4096,
    "normal_size": 2048,
    "cage": 0.008,
    "ray": 0.03,
}


class BlinkSweep(_Strict):
    """Keywords of `blender_wrap.sweep_blink`; a key left out takes that function's own default."""

    close: Pair | None = None
    up_band: Pair | None = None
    lo_band: Pair | None = None
    lift: Num | None = None
    tint: Pair | None = None
    smooth: int | None = None
    wl_r: Pair | None = None
    out_fade: Pair | None = None
    corner_smooth: int | None = None
    corner_relax: int | None = None
    inner_relax: int | None = None
    lo_fade: Pair | None = None
    arc: Num | None = None
    lash_w: Num | None = None
    overlap: Num | None = None


class TeethCover(_Strict):
    """A sculpt that rests in an open grin has its teeth painted on: on the wrapped head that paint lies on the
    (closed) lips. A copy of the colour bake has its texels near the lips (faces within `reach` m) that are bright
    and unsaturated (`lum`, `sat`, display values; grown `grow` px) filled in from the texels round them (`iters`
    averaging passes, times `tone`); it is shown as the closing `keys` come on (their weighted sum, clamped).
    With `lip_rgb` (display sRGB, sampled from the 2D target's lips) the lips themselves are repainted by the same
    factor: that colour, the upper lip times `upper_mul` (under the moustache's shade), a darker `seam_rgb` line
    where the lips meet (the inner lips, fading over `seam_w` m), and roughness at least `lip_rough` (the
    bake's teeth paint is glossy); the paint's weight is smoothed `soften` passes into the skin round it and fades toward the
    corners from `taper[0]` to `taper[1]` of the mouth's half width; with `under_rgb` the skin under the lower
    lip takes that shade, `under_amt` at the lip fading over `under_w` m. `lip_keys` (default `keys`) weights the
    closing keys for the lip repaint alone (a smile's lips nearer the skin). With `lower_shape` (depth, width,
    softness) the lower lip's paint keeps only a crescent on the `neutral` key: under the meeting line, `width`
    times the visible upper lip's half width, `depth` times the lip's own depth at the middle, falling off as a half
    ellipse to the corners, its edge softened over `softness` m; outside it the lip takes the chin's stubble paint
    (see WedgeBeard), so it is no wider than the upper lip and its ends are round; `lower_rgb` (display sRGB) gives
    the lower lip its own colour, and with `seam_low_mm` the seam fades out on lower-lip vertices more than that
    many mm below the lip's top on `neutral` (the inner lip rolled out there drew a dark line under the lip)."""

    keys: dict[str, Num]
    reach: Num = 0.006
    lum: Num = 0.6
    sat: Num = 0.33
    grow: int = 2
    iters: int = 600
    tone: Num = 1.0
    lip_rgb: tuple[Num, Num, Num] | None = None
    upper_mul: Num = 0.85
    seam_rgb: tuple[Num, Num, Num] = (0.3, 0.15, 0.1)
    seam_w: Num = 0.0012
    lip_rough: Num = 0.55
    soften: int = 0
    taper: tuple[Num, Num] | None = None
    under_rgb: tuple[Num, Num, Num] | None = None
    under_w: Num = 0.006
    under_amt: Num = 0.6
    lip_keys: dict[str, Num] | None = None
    lower_shape: tuple[Num, Num, Num] | None = None
    lower_rgb: tuple[Num, Num, Num] | None = None
    seam_low_mm: Num | None = None


class WedgeBeard(_Strict):
    """A grinning sculpt's lower lip, below the wrapped head's closed lips, is bare skin with no beard: the wedge
    (skin below the lower lip within `reach` m of it, off the mouth's inside, where the beard's root density
    within 3 mm is under `gap` times the beard's own: all below gap[0], none past gap[1]; smoothed `smooth` passes) takes, as the closing keys come on, stubble paint
    sampled from the chin straight below it (the wedge's height plus `shift` m down; with `sample = "side"`, from
    the stubbled skin beside it instead, each half moved out by the wedge's half width plus `side_margin` m and
    the halves crossfaded over 8 mm at the middle, as a plain shift in the image by the texture's step across the
    face there, so the copy keeps its grain; mixed by the weight times `boost`, at most 1) and short beard strands like
    the source's (`density` times the chin's root density) that grow in by the same keys and follow the face."""

    reach: Num = 0.03
    gap: tuple[Num, Num] = (0.15, 0.5)
    smooth: int = 6
    shift: Num = 0.004
    density: Num = 1.0
    seed: int = 91
    sample: str = "below"
    side_margin: Num = 0.006
    boost: Num = 1.0


# The standard face controls (5:4:15a, 5:4:15g): the 52 ARKit blendshapes, by their exact ARKit names (the order of
# MPFB's FaceService.ARKIT_FACEUNITS), and the tongue controls the speech driver solves for (5:4:15e).
ARKIT_NAMES: tuple[str, ...] = (
    "browDownLeft", "browDownRight", "browInnerUp", "browOuterUpLeft", "browOuterUpRight", "cheekPuff", "cheekSquintLeft",
    "cheekSquintRight", "eyeBlinkLeft", "eyeBlinkRight", "eyeLookDownLeft", "eyeLookDownRight", "eyeLookInLeft", "eyeLookInRight",
    "eyeLookOutLeft", "eyeLookOutRight", "eyeLookUpLeft", "eyeLookUpRight", "eyeSquintLeft", "eyeSquintRight", "eyeWideLeft",
    "eyeWideRight", "jawForward", "jawLeft", "jawOpen", "jawRight", "mouthClose", "mouthDimpleLeft", "mouthDimpleRight",
    "mouthFrownLeft", "mouthFrownRight", "mouthFunnel", "mouthLeft", "mouthLowerDownLeft", "mouthLowerDownRight", "mouthPressLeft",
    "mouthPressRight", "mouthPucker", "mouthRight", "mouthRollLower", "mouthRollUpper", "mouthShrugLower", "mouthShrugUpper",
    "mouthSmileLeft", "mouthSmileRight", "mouthStretchLeft", "mouthStretchRight", "mouthUpperUpLeft", "mouthUpperUpRight",
    "noseSneerLeft", "noseSneerRight", "tongueOut",
)
TONGUE_CONTROLS: tuple[str, ...] = (
    "tongueTipUp", "tongueTipDown", "tongueTipLeft", "tongueTipRight", "tongueRollUp", "tongueRollDown", "tongueRollLeft",
    "tongueRollRight", "tongueUp", "tongueDown", "tongueLeft", "tongueRight", "tongueIn", "tongueStretch", "tongueWide", "tongueNarrow",
)


class Arkit(_Strict):
    """The standard ARKit face rig on a wrapped head (5:4:15g; absent: the 5:4:7k key set). Each ARKit key is a
    composite over units: `fu_<name>` (MPFB's faceunits01 ARKit target of that name, through the wrap), `expr_*`
    (MPFB's face units), `kit_*` (the wrap's own units; `kit_blink_L`/`_R` are kit_blink's sides); `mixes` replaces
    a key's default `{fu_<name>: 1}`. `rest = "neutral"` folds the `neutral` composite into the rest shape (a smiling
    sculpt then rests relaxed and `mouthSmile*` brings the smile back); `"sculpt"` keeps the sculpt's own rest.
    `guard` names the keys that get the inner-lip guard (the viseme fix: an inner lip never below the visible lip
    in front of it); `seal` builds `mouthClose` so that `jawOpen + mouthClose` closes the lips over the open jaw
    (blender_arkit.seal_close: full to `seal[0]` mouth half-widths, the skin following over `seal[1]` m, the upper
    lip taking `seal[2]` of the gap; None keeps MPFB's own mouthClose target); `eye_gain` scales the eyeball
    turn read off MPFB's eye helpers under the eyeLook targets; `tongue_len` is the tongue controls' reference
    length (m, at the sculpt's scale; see blender_arkit.tongue_poses); `views` are the 5:4:7k key names as ARKit
    mixes (blender_arkit.VIEWS by default), saved on the head as `face_views`; `seal_unfold` (passes) unfolds the
    sealed sum `jawOpen + mouthClose` where its lower lip folds over and keeps the difference as `mouthClose`;
    `rest_close` closes lips left parted at rest (the sealing of `seal` measured at rest, open gaps only, times
    this) in the rest shape; `boost` eases the named keys' response out
    (blender_arkit.ease_keys: the key moves the face by (1 - b) k + b (1 - (1 - k)^3) of its motion at value k, b <= 1),
    so the small values a speech model sends read; `seal_iters` (passes) seals the sum `jawOpen + mouthClose` again
    after `seal`, open gaps only (the corner slits the first pass leaves, 5:4:15s)."""

    rest: Literal["sculpt", "neutral"] = "neutral"
    mixes: dict[str, dict[str, Num]] = Field(default_factory=dict)
    guard: list[str] | None = None
    seal: tuple[Num, Num, Num] | None = (0.9, 0.025, 0.35)
    eye_gain: Num = 1.0
    tongue_len: Num = 0.04
    views: dict[str, dict[str, Num]] | None = None
    seal_unfold: int | None = None
    rest_close: Num | None = None
    seal_iters: int | None = None
    boost: dict[str, Num] | None = None

    @field_validator("mixes", "boost")
    @classmethod
    def _names(cls, v):
        bad = sorted(k for k in (v or {}) if k not in ARKIT_NAMES)
        if bad:
            raise ValueError(f"arkit: not ARKit names: {', '.join(bad)}")
        return v

    @field_validator("boost")
    @classmethod
    def _boost(cls, v):
        if v and any(not 0 <= b <= 1 for b in v.values()):
            raise ValueError("arkit.boost: each between 0 and 1 (above 1 the eased response is not monotonic)")
        return v


class WrapSettings(_Strict):
    """Every tunable of the head wrap (`blender_wrap.build`); see WRAP_DEFAULTS for what each does."""

    rest_seal: Num
    rest_smile: Num
    source_smiles: bool
    tps_reg: Num
    wrap_iters: int
    neck_keep: Num
    eye_keep: Triple
    mouth_keep: Pair
    nose_keep: Pair
    lid_iters: int
    lid_gain: Num
    lid_extra_deg: Pair
    blink_sweep: BlinkSweep
    lid_tone: Num
    delta_gain: Pair
    normal_zmin: Num
    bag_keep_rings: int
    corner_hold: Triple
    unfold_relax_keys: list[str]
    part_hold_by_key: dict[str, Triple]
    part_units: list[str]
    corner_hold_by_key: dict[str, Triple]
    tongue_glow: Num
    corner_hold_keys: list[str]
    corner_smooth_keys: list[str]
    corner_smooth: int
    corner_relax_keys: list[str]
    corner_relax: int
    seam_fall: Pair
    tail_cover: Pair
    corner_in_fall: Pair
    teeth_rgb: Triple
    part_offsets: dict[str, dict[str, Triple]]
    open_tail_cover: Num
    unfold_reach: Num
    neutral_tail_cover: Num
    open_unfold_reach: Num
    unfold_iters: int
    narrow_relax: int
    narrow_unfold_reach: Num
    lip_tail: Num
    bake_size: int
    normal_size: int
    cage: Num
    ray: Num
    head_name: str | None = Field(default=None, description="prefix of the sculpt's head object (default `head`)")
    # opt-in (absent: the code's own composites; ada_wrap8 sets none of them)
    composites: dict[str, dict[str, Num]] | None = Field(default=None, description="composite keys replacing blender_wrap.COMPOSITES entries by name")
    neutral: dict[str, Num] | None = Field(default=None, description="the `neutral` composite of a smiling sculpt (default blender_wrap.NEUTRAL)")
    teeth_cover: TeethCover | None = Field(default=None, description="a grinning sculpt's teeth paint, covered as the closing keys come on")
    lower_round: tuple[Num, Num, Num] | None = Field(default=None, description="kit unit kit_lower_round (built only when a composite uses it): the lower lip drawn in toward the middle, by [0] at its top and [1] at its bottom (fractions of its offset from the middle at 1), so it is no wider than the upper lip and its ends round off; the skin below follows, fading over [2] m")
    lip_relax: dict[str, int] | None = Field(default=None, description="per composite: passes relaxing the lower lip's surface (its outline smoothed)")
    wedge_beard: WedgeBeard | None = Field(default=None, description="stubble paint and beard strands on the bare skin under a grinning sculpt's lower lip, as the closing keys come on")
    teeth_row: tuple[Num, Num, Num, Num] | None = Field(default=None, description="the tooth rows' half width, upper and lower tooth height and arch (m), e.g. measured off a grinning sculpt's painted teeth; default the mouth's (0.6 of its clamped half width, 8.8 and 6.8 mm, arch 6 mm)")
    beard_off_lips: Num | None = Field(default=None, description="beard strands whose root's nearest wrapped-head vertex has a lip weight above this are removed (the beard stops at the lip border)")
    lip_full: tuple[Num, Num] | None = Field(default=None, description="kit unit kit_lip_full (built only when a composite uses it): the upper and lower lip filled out forward at their middles (m), fading to nothing at their borders")
    lid_rim: tuple[Num, Num, Num] | None = Field(default=None, description="the open eye's lid margins (out to [0] eye radii from the eyeball's centre, in front) in the lid skin's colour with no subsurface scattering, and a dark lash line along the upper lid's margin (the skin nearest the eyeball at each azimuth and [2] eye radii past it) at [1] times that colour, open or closed")
    lip_thin: tuple[Num, Num, Num] | None = Field(default=None, description="kit unit kit_lip_thin (built only when a composite uses it): the upper and lower lip's height toward their meeting line, fractions at 1, and the fade above and below them (m)")
    arkit: Arkit | None = Field(default=None, description="the standard ARKit face rig (5:4:15g) in place of the 5:4:7k key set")
    own_parts: bool | None = Field(default=None, description="keep the source's own mouth interior (mouth_cavity, teeth_upper / _lower, gums_upper / _lower, tongue: a sculpt whose lips are cut apart over parts of its own, 5:4:15h) in place of the parts built from MPFB's helpers' boxes; they move as those would (the upper row and gums fixed, the lower with the jaw, the tongue with its helper and the tongue controls)")
    chin_bottom: bool | None = Field(default=None, description="match the chin's underside at the midline as a landmark too (MPFB's chin bottom sat 5 mm above Ada's sculpt's: the wrapped face read 3% shorter, 5:4:15u)")
    skin_gain: tuple[Num, Num, Num] | None = Field(default=None, description="per-channel gain on the baked skin colour (as stored, sRGB), so the wrapped head renders the cast stills head's skin colour (5:4:15u)")
    nose_plain: Literal["bridge"] | None = Field(default=None, description="where the plain nose colour over the nostrils' surround is sampled: None a ring 10 to 15 mm from the nostrils; 'bridge' only the nose's skin above them (the ring reached a blushed sculpt's cheeks, 5:4:15u)")
    lip_find: Literal["profile"] | None = Field(default=None, description="how the sculpt's mouth is found: None by lip colour (5:4:7k); 'profile' from the front profile's lip crease (a sculpt whose lips are painted barely redder than its skin, under a redder moustache, 5:4:15t)")
    under_eye_fill: tuple[Num, Num] | None = Field(default=None, description="(outer, fade) in eye radii: the skin below each eye, from under the lower lid to `outer`, repainted with the colour filled in from the skin around it (a sculpt's lower-lid paint baked as ghost lines, 5:4:15t)")
    teeth_place: tuple[Num, Num, Num, Num] | None = Field(default=None, description="(dy_u, dz_u, dy_l, dz_l) in m: the built upper and lower tooth rows moved forward by dy and up by dz from their places behind the lips (the lower still moves with the jaw; 5:4:15y)")
    under_lip_clone: tuple[Num, Num, Num, Num] | None = Field(default=None, description="(top, bottom, shift, gain), lengths in m: the baked colour on the skin from top to bottom below the lower lip's edge repainted from shift below it, times gain (the stubble and groove under a bearded sculpt's lower lip baked as a bare band, 5:4:15w)")
    lid_tint: tuple[Num, Num] | None = Field(default=None, description="(inner, outer) in eye radii: the closed lid's colour keeps its luminance and takes the hue of the median skin in that ring round each eye (a sculpt's pale painted upper lid spread over the whole closed lid, 5:4:15v)")
    lash_seam: Num | None = Field(default=None, description="width (m) of the closed lid's drawn lash line, placed where the blink pose's lids visibly meet seen from the front (on the open lid's edge it tucked under the lower lid, 5:4:15v)")
    hair_trim: tuple[Num, Num] | None = Field(default=None, description="(root gap, front gap) in m: scalp strands with a point over bare forehead skin (above the brows, farther than the root gap from every root, within the front gap in front of it) removed (a groom's stray loops under the parting, 5:4:15v)")
    own_parts_skip: list[str] | None = Field(default=None, description="with own_parts: the source's parts built as without it instead (B3c's low-poly teeth read jagged and sat behind the lips, 5:4:15t)")
    unfold_reach_by_key: dict[str, Num] | None = Field(default=None, description="per composite: the distance from the lips (m) within which its folds are unfolded, in place of unfold_reach / open_unfold_reach / narrow_unfold_reach (an opened jaw folds the skin under the chin too)")

    @classmethod
    def resolve(cls, over: dict[str, Any] | None = None) -> WrapSettings:
        return cls.model_validate({**WRAP_DEFAULTS, **(over or {})})

    def settings(self) -> dict[str, Any]:
        return self.model_dump(exclude_none=True)


class WrapVariant(_Strict):
    """An animation-track wrapped head (5:4:7k): saved as `.cache/candidates/<id>_wrap/<name>.blend`."""

    line: Literal["wrap"]
    legacy: bool = False
    src: str = Field(pattern=CANDIDATE_REF, description="the beauty candidate whose sculpt is wrapped, e.g. ada_B/B_parts7")
    wrap: WrapSettings = Field(default_factory=WrapSettings.resolve)

    @field_validator("wrap", mode="before")
    @classmethod
    def _defaults(cls, v: Any) -> Any:
        return {**WRAP_DEFAULTS, **v} if isinstance(v, dict) else v


# ------------------------------------------------------------------ Bram's beauty candidates (5:4:7i)


class BramImg(_Strict):
    """Proportions of Bram's bald front (fractions of the front image): crown, chin, iris centres, midline, eye
    opening width, the lip line and mouth corners."""

    crown: Num
    chin: Num
    right_eye: Pair
    left_eye: Pair
    mid_x: Num
    open_w: Num
    lip_y: Num
    mouth_x: Pair
    foot: Num | None = None  # the row of the mesh's lowest point (absent: the image bottom; B3, 5:4:15h: the foreground's bottom)
    stretch: Num | None = None  # the mesh's height over its front image's, at equal width: squashed back by it (B3, 5:4:15h)


class BramSlim(_Strict):
    """Slimmer torso: x (shoulders) and y (chest depth) scales about the spine, full between z0 and z1 (metres),
    fading to none at fade_lo (hips) and at the neck; the rest bones move with the mesh."""

    shoulders: Num = 1.0
    chest: Num = 1.0
    z: Quad = (0.95, 1.15, 1.5, 1.6)  # fade in from z[0] to z[1], full to z[2], fade out by z[3]


class BramFinish(_Strict):
    """A garment's finish after the kit (`blender_bram.coat_and_vest`): albedo value scale (sRGB), roughness,
    sheen and clear-coat weights, specular level."""

    value: Num = 1.0
    roughness: Num | None = None
    sheen: Num | None = None
    coat: Num | None = None
    specular: Num | None = None


class BramGroom(_Strict):
    """Bram's strand groom (`blender_bram.groom`)."""

    guides: int | None = None
    children: int | None = None
    seed: int | None = None
    top_len: Pair | None = None  # quiff length as head heights: base + front share
    lift: Num | None = None  # how far the front stands off the scalp
    wave: Pair | None = None  # wave amplitude range, head heights
    tousle: Num | None = None  # per-strand direction scatter
    top_az: Num | None = None  # the long top reaches this far round from the front (degrees)
    root_forward: Num | None = None  # the front roots' push forward (over the brow) and up as they stand
    root_up: Num | None = None
    root_out: Num | None = None  # ... and out along the scalp normal
    side_len: Num | None = None  # sides and nape length, head heights
    side_up: Num | None = None  # sides combed up toward the crown this much
    back_fall: Num | None = None  # behind the ears the comb turns down (0: straight back)
    sweep: Num | None = None  # the front's comb turned toward his left by this angle (radians; negative: his right)
    root_shell: bool | None = None
    edge: Num | None = None  # a soft hairline: hair thins, shortens and fines over this band (normalised skull height)
    edge_jitter: Num | None = None  # an irregular hairline
    clump_spacing: Num | None = None  # children spread about their guide (head heights): larger reads as clumps
    radius: Pair | None = None  # strand radius root, tip (metres)
    frizz: Num | None = None  # per-point jitter of the children (head heights): low reads smooth
    smooth: int | None = None  # Laplacian passes over each guide: removes kinks from the shell clamp and root step
    spread_roots: bool | None = None  # children are their guide moved along the scalp (no sideways kink at the root)  # the hair's shell starts at each root's own depth (no overhang off the hairline)
    colour_gain: Num | None = None  # sRGB factor on the target's sampled hair colour
    roughness: Num | None = None


class BramBeard(_Strict):
    """Short boxed beard: curves over the painted beard area (`blender_bram.stubble`); `edge` (0-1 of the
    darkness band) fades density and length out toward the cheeks and neck."""

    n: int | None = None
    edge: Num | None = None
    len: Pair | None = None
    radius: Pair | None = None
    colour_gain: Num | None = None  # sRGB factor on the target's sampled hair colour


class BramSkin(_Strict):
    """The head's skin after the shared subsurface setup: subsurface weight, saturation and value of the texture."""

    sss: Num | None = None
    sat: Num | None = None
    value: Num | None = None
    strength: Num | None = None  # how much of the calibrated gain (`calibrate`) the skin takes, 0-1


class BramGarment(_Strict):
    """A body garment's colour after the kit, calibrated like the skin: `strength` of the gain, and `flatten`
    (0-1) toward its own median colour (evens out a mottled texture)."""

    strength: Num | None = None
    flatten: Num | None = None
    recolor: Num | None = None  # (0-1) toward the target's own garment hue and saturation (bram.GARMENT_BOXES), luminance kept
    sheen: Num | None = None  # the BSDF's (white) sheen weight within the garment; the kit's wool sheen washes it toward white


class BramCollar(_Strict):
    """B2e: the stand-up shearling collar folded back into open lapels and the scarf loosened (5:4:7i)."""

    hinge_z: Num | None = None  # height of the collar's fold line (m)
    fold: Num | None = None  # the most degrees the collar turns outward and down
    lie: Num | None = None  # degrees below horizontal the folded collar lies (outward, on the shoulder)
    fold_smooth: int | None = None  # passes evening the fold angle around the neck (no lone flap)
    fold_span: Num | None = None  # height above the hinge over which the fold reaches full angle (m)
    squash: Num | None = None  # share of the collar's height above the hinge kept at the sides and back (1: all)
    reach: Num | None = None  # radius from the neck axis within which the collar folds (m)
    scarf_out: Num | None = None  # the scarf's radius grows by this share at the top of its roll
    scarf_drop: Num | None = None  # ... and drops by this much (m)
    diffuse: int | None = None  # passes spreading the displacement over the mesh
    scarf_cap: Num | None = None  # the scarf above this height is pressed down toward it (its back wall, once behind the collar)
    front: Num | None = None  # -sin(angle) above which the front lapels start to be kept as they are (0.5)
    front_fold: Num | None = None  # share of the fold the front lapels' tops take too (0: none)
    relax: int | None = None  # smoothing passes over the folded collar (its ragged old top edge)
    label_smooth: int | None = None  # passes taking each vertex's scarf/collar label as a neighbourhood majority


class BramEyeOpen(_Strict):
    """The carved eye opening narrowed about the iris centre (smaller, relaxed, smiling eyes): `width`, `height`
    (upper lid lowered), `lower` (lower lid raised); `size` the eyeball radius factor. Lids left over the painted
    eye are painted with the lid's own skin."""

    width: Num | None = None
    height: Num | None = None
    lower: Num | None = None
    size: Num | None = None


class BramVariant(_Strict):
    """A Bram beauty candidate (5:4:7i), built by `blender_bram.assemble`: `.cache/candidates/bram_B/<name>.blend`."""

    line: Literal["B"]
    builder: Literal["bram"]
    legacy: bool = False
    head: Literal["head", "head2", "head3"]  # head: the neutral multi-view head (B1); head2: the grin, single view (B2);
    # head3: the relaxed closed mouth, single view, lips cut and a mouth interior (the animation head, 5:4:15h)
    head_variant: int = 1
    head_h: Num
    chin_z: Num
    cut: Pair
    smile: Num = 0  # closed-mouth smile baked into the sculpt (0: the sculpt's own expression)
    img: BramImg
    brow: list[Triple] | None = None  # his right brow (x, y, half-thickness), outer end first; mirrored
    lid: list[Triple] | None = None  # his right upper lid line, outer corner first; mirrored
    lid_low: list[Triple] | None = None  # his right lower lid line, outer corner first (with `lid`: the opening the kit carves)
    eyes: Eyes | None = None
    brows: Strands | None = None
    lashes: Strands | None = None
    body_hints: list[BodyHint]
    no_gain: list[str] = Field(default_factory=list)
    vest: BodyHint | None = None  # the vest's texture range, recoloured to the target's sampled vest
    vest_zone: Triple | None = None  # where the vest is: half width, z from, z to (metres, front of the torso)
    vest_finish: BramFinish | None = None
    slim: BramSlim | None = None
    coat: BramFinish | None = None
    groom: BramGroom | None = None
    beard: BramBeard | None = None
    chin_fix: bool = False
    skin: BramSkin | None = None
    # colours calibrated on the look-dev stage: the target's pixels over this built candidate's look-dev portrait
    calibrate: str | None = None
    garments: dict[str, BramGarment] | None = None
    eye_open: BramEyeOpen | None = None
    collar: BramCollar | None = None  # B2e: open lapels and a looser scarf
    eye_depth: Num = 0.8  # eyeball centre this many radii behind the sculpt's eye surface
    head_y: Num | None = None  # shift (m) of the head along y from its neck-axis placement, - forward (B3, 5:4:15h)
    iris_gain: Num = 1.0  # sRGB factor on the target's sampled iris colour (the eye shader renders it lighter)

    def settings(self) -> dict[str, Any]:
        return self.model_dump(exclude={"line", "legacy", "builder"}, exclude_none=True, by_alias=True)


def _line_tag(v: Any) -> str | None:
    if isinstance(v, dict):
        return "bram" if v.get("builder") == "bram" else v.get("line")
    return "bram" if isinstance(v, BramVariant) else getattr(v, "line", None)


Variant = Annotated[
    Annotated[PartsVariant, Tag("B")] | Annotated[WrapVariant, Tag("wrap")] | Annotated[BramVariant, Tag("bram")],
    Discriminator(_line_tag),
]


def check_names(v: dict[str, Any]) -> dict[str, Any]:
    for name in v:
        if not re.match(CANDIDATE_NAME, name):
            raise ValueError(f"candidate variant name {name!r}: letters, digits, _ and - only")
    return v


# ------------------------------------------------------------------ resolution for the builders


class LegacyVariant(ValueError):
    """A legacy variant is never rebuilt."""


def _variant(recipe: Any, cid: str, name: str, kind: type, build: bool = False) -> Any:
    ch = recipe.characters.get(cid)
    if ch is None:
        raise KeyError(f"no character {cid!r} in the recipe")
    v = ch.candidates.get(name)
    if not isinstance(v, kind):
        known = sorted(n for n, x in ch.candidates.items() if isinstance(x, kind))
        raise KeyError(f"no {kind.__name__} `characters.{cid}.candidates.{name}` in the recipe (known: {', '.join(known) or 'none'})")
    if build and v.legacy:
        raise LegacyVariant(f"`characters.{cid}.candidates.{name}` is legacy (built by code that has since moved on) and is "
                            f"never rebuilt; start a new candidate from it with `studio character copy <scene> {cid} {name} <new>`")
    return v


def parts_settings(recipe: Any, cid: str, name: str, build: bool = False) -> dict[str, Any]:
    """Settings dict of a beauty candidate, as `blender_parts.assemble` takes it (`build`: refuse a legacy one)."""
    return _variant(recipe, cid, name, PartsVariant, build).settings()


def bram_settings(recipe: Any, name: str, build: bool = False) -> dict[str, Any]:
    """Settings dict of a Bram candidate, as `blender_bram.assemble` takes it (`build`: refuse a legacy one)."""
    return _variant(recipe, "bram", name, BramVariant, build).settings()


def wrap_variant(recipe: Any, cid: str, name: str, build: bool = False) -> tuple[str, dict[str, Any]]:
    """(source candidate ref, settings dict) of a wrapped head, as `blender_wrap.build` takes them."""
    v = _variant(recipe, cid, name, WrapVariant, build)
    return v.src, v.wrap.settings()


# ------------------------------------------------------------------ built candidates: the record, the guard, copies


def built_path(cid: str, name: str, v: PartsVariant | WrapVariant) -> Path:
    """`.cache/candidates/<id>_<line>/<name>.blend`."""
    from . import cache

    return cache.candidate_path(f"{cid}_{v.line}/{name}")


def record_path(blend: Path) -> Path:
    """The build record saved beside a candidate file (`<name>.json`): what it was built from."""
    return blend.with_suffix(".json")


def write_record(blend: Path, record: dict[str, Any]) -> Path:
    p = record_path(blend)
    p.write_text(json.dumps(record, indent=1, sort_keys=True, default=str) + "\n")
    return p


def set_guard(recipe: Any, path: str) -> str | None:
    """Why `studio set` refuses `path` (a value of a candidate whose file is built), or None."""
    parts = path.split(".")
    if len(parts) < 4 or parts[0] != "characters" or parts[2] != "candidates":
        return None
    ch = recipe.characters.get(parts[1])
    v = ch.candidates.get(parts[3]) if ch is not None else None
    if v is None or not built_path(parts[1], parts[3], v).exists():
        return None
    return (f"{'.'.join(parts[:4])} is built ({built_path(parts[1], parts[3], v).name} under .cache/candidates/{parts[1]}_{v.line}/) "
            f"and candidates are immutable: run `studio character copy {recipe.scene_id} {parts[1]} {parts[3]} <new name>` and set "
            f"the copy, or pass --force-built to edit the recipe of the built candidate anyway")


def _canon(d: Any) -> str:
    return json.dumps(d, sort_keys=True, separators=(",", ":"), default=str)


_HEADER = re.compile(r"^\[([^\[\]]+)\]\s*(#.*)?$")


def copy_text(text: str, cid: str, src: str, dst: str) -> str:
    """The recipe text with `characters.<cid>.candidates.<src>` (and its sub-tables) copied as `<dst>` after the
    character's last candidate table; the copy is never legacy. Refuses a name taken in the recipe or by a file."""
    from .recipe import RecipeError, load_text

    if not re.match(CANDIDATE_NAME, dst):
        raise RecipeError(f"candidate variant name {dst!r}: letters, digits, _ and - only")
    r = load_text(text)
    ch = r.characters.get(cid)
    if ch is None:
        raise RecipeError(f"no character {cid!r} in the recipe")
    if src not in ch.candidates:
        raise RecipeError(f"no `characters.{cid}.candidates.{src}` in the recipe (known: {', '.join(ch.candidates) or 'none'})")
    if dst in ch.candidates:
        raise RecipeError(f"`characters.{cid}.candidates.{dst}` already exists in the recipe")
    v = ch.candidates[src]
    if built_path(cid, dst, v).exists():
        raise RecipeError(f"{dst} is already a built candidate (.cache/candidates/{cid}_{v.line}/{dst}.blend); pick a new name")
    lines = text.splitlines(keepends=True)
    heads = [(i, m.group(1).strip()) for i, ln in enumerate(lines) if (m := _HEADER.match(ln.strip()))]
    pre, base = f"characters.{cid}.candidates.{src}", f"characters.{cid}.candidates."

    def owned(name: str, p: str) -> bool:
        return name == p or name.startswith(p + ".")

    def block_end(k: int) -> int:  # index past the table at heads[k] (up to the next header)
        return heads[k + 1][0] if k + 1 < len(heads) else len(lines)

    mine = [k for k, (_, n) in enumerate(heads) if owned(n, pre)]
    if not mine or heads[mine[0]][1] != pre:
        raise RecipeError(f"{pre} is not written as its own [table]; copy it by hand")
    new: list[str] = []
    for k in mine:
        body = lines[heads[k][0] + 1 : block_end(k)]
        while body and not body[-1].strip():
            body.pop()
        hdr = f"[characters.{cid}.candidates.{dst}{heads[k][1][len(pre):]}]\n"
        if heads[k][1] == pre:
            while body and body[0].lstrip().startswith("#"):  # the source's note describes the source
                body.pop(0)
            body = [f"# copy of {src} (`studio character copy`, 5:4:7d): say here what changes\n"] + [
                ln for ln in body if not re.match(r"^\s*legacy\s*=", ln)]
        new += ["\n" if new else "", hdr, *body]
    last = max(k for k, (_, n) in enumerate(heads) if n.startswith(base))
    at = block_end(last)
    while at > 0 and not lines[at - 1].strip():
        at -= 1
    out = "".join(lines[:at] + ["\n"] + new + lines[at:])
    got = load_text(out).characters[cid].candidates[dst]
    if got.model_dump(exclude={"legacy"}) != v.model_dump(exclude={"legacy"}) or got.legacy:
        raise RecipeError(f"copying {pre} as text changed its values; copy it by hand")
    return out


# ------------------------------------------------------------------ drift: does a built candidate still match its recipe?


def _parts_drift(recipe: Any, cid: str, name: str, v: PartsVariant, blend: Path) -> str | None:
    """Compare the variant's assemble key with the one recorded for the file. The record names the body and head
    meshes it was built from, so the check needs no mesh planning; a file built before records were kept is matched
    once against the cached `assemble` stage of the recipe's key (byte for byte) and its record written then."""
    from . import cache
    from .sprint import parts

    S = v.settings()
    rec = record_path(blend)
    if rec.exists():
        r = json.loads(rec.read_text())
        built, up = r.get("assemble_key"), r.get("upstream")
        key = parts.assemble_key(S, tuple(up)) if up else parts.recipe_assemble_key(recipe, S)
        return None if built == key else f"its recipe gives assemble key {key[:12]}, the file was built at {str(built)[:12]}"
    body, head = parts.assemble_inputs(recipe, S)
    up = (body.parent.name, head.parent.name)
    key = parts.assemble_key(S, up)
    stage = cache.stage_dir("assemble", key) / "character.blend"
    if cache.has("assemble", key) and stage.exists() and stage.stat().st_size == blend.stat().st_size:
        import filecmp

        if filecmp.cmp(stage, blend, shallow=False):
            write_record(blend, {"line": "B", "name": name, "assemble_key": key, "upstream": list(up), "settings": S})
            return None
    return f"its recipe gives assemble key {key[:12]}, whose cached stage does not hold this file"


def _bram_drift(v: BramVariant, blend: Path) -> str | None:
    rec = record_path(blend)
    if not rec.exists():
        return "no build record (.json beside it) to compare with"
    built = json.loads(rec.read_text()).get("settings")
    now = v.settings()
    if _canon(built) == _canon(now):
        return None
    keys = sorted(k for k in set(now) | set(built or {}) if _canon(now.get(k)) != _canon((built or {}).get(k)))
    return f"settings differ from the build's in {', '.join(keys)}"


def _wrap_drift(v: WrapVariant, name: str, blend: Path) -> str | None:
    from . import cache

    rec = record_path(blend)
    if rec.exists():
        r = json.loads(rec.read_text())
        src_built, settings_built = r.get("src"), r.get("settings")
    else:  # built before records were kept: the debug dir's params (old ones hold only the overrides of the defaults)
        pf = cache.CACHE_DIR / "wrap" / name / "build_params.json"
        if not pf.exists():
            return "no build record (.json beside it, or .cache/wrap/<name>/build_params.json) to compare with"
        params = json.loads(pf.read_text())
        src_built = params.pop("src", None)
        params.pop("out", None), params.pop("debug_dir", None)
        settings_built = {**WRAP_DEFAULTS, **params}
    msgs = []
    p = Path(src_built or "")
    if (p if p.is_absolute() else cache.STUDIO_ROOT / p).resolve() != cache.candidate_path(v.src).resolve():
        msgs.append(f"src {v.src} but built from {src_built}")
    if _canon(settings_built) != _canon(v.wrap.settings()):
        now = v.wrap.settings()
        keys = sorted(k for k in set(now) | set(settings_built or {}) if _canon(now.get(k)) != _canon((settings_built or {}).get(k)))
        msgs.append(f"wrap settings differ from the build's in {', '.join(keys)}")
    return "; ".join(msgs) or None


def drift(recipe: Any) -> list[tuple[str, str]]:
    """(level, message) for every built candidate of the recipe: `warning` when its recipe variant no longer matches
    what its file was built from, `info` for a legacy one (not checked). Never raises."""
    out: list[tuple[str, str]] = []
    for cid, ch in recipe.characters.items():
        for name, v in ch.candidates.items():
            blend = built_path(cid, name, v)
            if not blend.exists():
                continue
            where = f"characters.{cid}.candidates.{name}"
            if v.legacy:
                out.append(("info", f"{where}: legacy, not checked against its file"))
                continue
            try:
                why = (_parts_drift(recipe, cid, name, v, blend) if isinstance(v, PartsVariant)
                       else _bram_drift(v, blend) if isinstance(v, BramVariant) else _wrap_drift(v, name, blend))
            except Exception as e:  # noqa: BLE001  (a missing upstream mesh, say: still only a warning)
                why = f"could not be checked ({type(e).__name__}: {e})"
            if why:
                out.append(("warning", f"{where} no longer matches its built file {blend.parent.name}/{blend.name}: {why}"))
    return out
