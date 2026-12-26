"""Performance recipes and `studio perform` (bake, measure, playblast, take).

Implements 5:4:14a, 5:4:15i, 5:4:15j, 5:4:15k, 5:4:15l, 5:4:17a, 5:4:17c, 5:4:17d, 5:4:17e, 5:4:17g, 5:4:17h, 5:4:17i, 5:4:17j, 5:4:17k, 5:4:17l, 5:4:17m, 5:4:17n, 5:4:18a, 5:4:18c, 5:4:18d,
5:4:19, 5:4:19b.
"""

from __future__ import annotations

import hashlib
import json
import shutil
import subprocess
import tomllib
from pathlib import Path
from typing import Literal

import tomlkit
from PIL import Image
from pydantic import Field, ValidationError, model_validator

from . import cache
from .recipe import PRESETS_DIR, Camera, Recipe, RecipeError, _Strict, recipe_path, scene_dir


class Playblast(_Strict):
    camera: str
    width: int = 1280
    height: int = 720
    samples: int = 8
    # "cycles": path traced and denoised at `samples` with the stills' exposure and white balance, for
    # close-ups judged on the real face (5:4:17j); "eevee" the fast preview
    engine: Literal["eevee", "cycles"] = "eevee"
    # a `providers.toml` [render_hosts] name that renders a Cycles playblast's frames (5:4:17k); not keyed
    host: str | None = None


class Listen(_Strict):
    """A listener layer (5:4:17d): breathing, small nods, and gaze that follows the speaker's prop while it
    moves and otherwise rests on the speaker's eyes."""

    watch: str
    nods: list[float] = Field(default_factory=list)  # s, the moment each nod bottoms out
    nod_deg: float = 4.0
    breath_hz: float = 0.25
    breath_deg: float = 0.7
    head_follow: float = 0.3  # share of the gaze turn the head takes
    cradles: str | None = None  # a prop held in the cast pose's hands, which moves with them


class Audio(_Strict):
    """A character's dialogue in the playblast (5:4:17h): a wav under the scene's performances/audio/."""

    file: str
    start: float = 0.0  # s into the shot where the audio's first sample plays (negative trims its head)
    gain_db: float = 0.0


class Face(_Strict):
    """Face curves layered over the body bake (5:4:19): the `studio speech` output (5:4:15e)."""

    curves: str  # "speech:<key or key prefix>" or "capture:<...>" for a cached speech or capture stage, or a curves.json path under the scene's speech/
    start: float = 0.0  # s into the shot where the curves' first frame plays
    gain: float = 1.0
    # The lip seal (5:4:15j): where the speech model's own lips are together, the character's are sealed too.
    seal: bool = False
    seal_closed_cm: float = 0.08  # the model's lip gap (5:4:15f) counted as fully closed
    seal_open_cm: float = 0.2  # ... and as open (no seal); a smooth ramp between
    seal_press: float = 0.25  # mouthPress added at a full seal, so the lips meet with a little pressure
    seal_jaw: float = 0.4  # share of the jaw's opening closed at a full seal
    seal_floor: float = 0.0  # jawOpen (and mouthClose matched to it) kept at least this at a full seal
    seal_close: float = Field(default=1.0, ge=0, le=4)  # mouthClose as a multiple of jawOpen at a full seal (1: the matched pair)
    bilabials: list[tuple[float, str]] = Field(default_factory=list)  # (s into the line, label): measured on the mesh (5:4:18c)
    # The rig's gains (5:4:15k): control -> gain, or [gain, exponent]; written by `studio calibrate-face`.
    gains: dict[str, float | tuple[float, float]] = Field(default_factory=dict)


class Eyes(_Strict):
    """The eye layer over the speech curves (5:4:15c, 5:4:15i): blinks, small darts and a gaze target, set
    through the face's own eyeBlink and eyeLook controls."""

    per_minute: float = Field(default=16.0, ge=0, le=40)  # blinks a minute in all: spontaneous ones fill in after the phrase blinks
    phrase_blinks: list[float] = Field(default_factory=list)  # s: a blink at each phrase boundary
    blink_s: float = 0.28  # one blink, closing quicker than it opens
    seed: int = 1
    look: str | None = None  # a character id (its eyes) or "camera"; none keeps the head's straight ahead
    look_offset: tuple[float, float, float] = (0.0, 0.0, 0.0)  # m added to the target in world space (an eyeline cheat)
    cheat: float = Field(default=0.0, ge=0, le=1)  # share of the angle from the target toward the shot's camera, seen from the eyes
    darts_per_s: float = Field(default=0.9, ge=0, le=4)  # small saccades about the target ("scatter")
    dart_deg: float = 1.2
    # "triangle": fixations alternate between the listener's two eyes and drop to the mouth (a character target only)
    dart_pattern: Literal["scatter", "triangle"] = "scatter"
    triangle_scale: float = Field(default=1.0, gt=0, le=3)  # the listener's eyes-and-mouth triangle as seen, scaled
    triangle_hold: tuple[float, float] = (0.35, 0.9)  # s each look is held
    # (start s, end s, yaw deg toward the character's right, pitch deg up): a look away from the target and back
    glances: list[tuple[float, float, float, float]] = Field(default_factory=list)
    head_follow: float = 0.0  # share of the gaze turn (to the target, at most 15 deg, and of glances) the head takes, over the idle drift
    speech_nod_deg: float = 0.0  # the head dips with the phrase-level loudness of the character's line
    # the furthest the head's aim (cast, clip and follow) faces below level, from the rig's bind; a lower look is
    # the eyes'; the nods and beats ride on it (None: no limit)
    head_pitch_max_deg: float | None = Field(default=8.0, ge=0, le=45)
    lid_rest: float = Field(default=0.0, ge=0, le=0.5)  # eyeBlink held between blinks: the upper lid's rest over the iris


class Life(_Strict):
    """Upper-face life over the speech curves (5:4:15l): brows and head beats on the line's stressed
    syllables (found in its audio), the cheeks and lower lids rising with the smile."""

    brow_raise: float = Field(default=0.0, ge=0, le=1)  # browInnerUp at the line's strongest stress (ARKit units, before the gains)
    brow_outer: float = Field(default=0.6, ge=0, le=2)  # browOuterUp as a share of browInnerUp
    brow_vary: float = Field(default=0.0, ge=0, le=1)  # how much each raise differs in height, timing, outer share and side
    brow_seed: int = 1
    beat_deg: float = 0.0  # the head dips on each stressed syllable, by its strength
    phrase_nod_deg: float = 0.0  # a settling nod at each phrase's end
    phrase_tilt_deg: float = 0.0  # a head tilt held through each pause, alternating sides
    # authored head moves, shot seconds: [t0, t1, yaw deg toward her right, pitch deg up, roll deg toward her right shoulder]
    head_moves: list[tuple[float, float, float, float, float]] = Field(default_factory=list)
    smile_squint: tuple[float, float] = (0.0, 0.0)  # cheekSquint, eyeSquint per unit of mouthSmile
    stress_gap_s: float = 0.45  # no two stresses closer
    stress_share: float = Field(default=0.45, gt=0, le=1)  # the share of syllables counted stressed
    # the character's resting expression while she is not speaking: the rig's `face_views` view (5:4:15g) at
    # this weight, easing out over `rest_fade_s` before each phrase of the line and back in after it
    rest_view: str = "rest_smile"
    rest: float = Field(default=0.0, ge=0, le=1)
    rest_fade_s: float = Field(default=0.2, gt=0)
    # the resting expression's strength over the shot (5:4:17m): [shot s, times `rest`] keys, eased between them
    # (a listener's smile that grows on a word of the other's line); none keeps it at `rest`
    rest_keys: list[tuple[float, float]] = Field(default_factory=list)


class ClipCut(_Strict):
    """One stretch of a clip in a shot cut from several (5:4:17m): source seconds `start` to `end` of `clip`
    (default: the character's own), played from `at` s into the shot `speed` times as fast, cross-faded over
    `fade` s from whatever plays before it."""
    clip: str | None = None
    start: float = Field(ge=0)
    end: float
    at: float = Field(ge=0)
    speed: float = Field(default=1.0, gt=0.2, le=4.0)
    fade: float = Field(default=0.4, ge=0)

    @model_validator(mode="after")
    def _span(self):
        if self.end <= self.start:
            raise ValueError(f"a clip cut ends ({self.end}) after it starts ({self.start})")
        return self


class PerfCharacter(_Strict):
    # A look-dev candidate cast for this performance only (5:4:17i), e.g. an animation head (5:4:15g) in
    # place of the scene's stills cast; the scene's lit stage is built again with it.
    candidate: str | None = Field(default=None, pattern=r"^[A-Za-z0-9_][A-Za-z0-9_.-]*/[A-Za-z0-9_][A-Za-z0-9_.-]*$")
    motion: Literal["authored_arc", "clip"] = "authored_arc"  # the authored arc is the placeholder (5:4:16)
    clip: str | None = None  # with motion "clip": a GLB or FBX under the scene's clips/ (5:4:17e)
    clip_mirror: bool = False  # each side takes the other side's motion (a reach with the far hand)
    cuts: list[ClipCut] = []  # with a clip: stretches of it (and others) cut together, in shot order
    # the body skinned with volume kept (dual quaternions): elbows and shoulders keep their bulk instead of
    # collapsing into smooth tubes (5:4:17m); default on for a clip-driven character
    preserve_volume: bool | None = None
    # with a clip: a hand taken off the clip and laid on the table at its cast rest, [hand, from s, to s] (eased
    # 0.5 s each way), e.g. the near arm kept down while the far hand drinks (5:4:17m)
    table_hands: list[tuple[Literal["left", "right"], float, float]] = Field(default_factory=list)
    clip_legs: bool = False  # the clip drives the pelvis and legs too (otherwise they keep the seated cast pose)
    mouth_below_eyes: float = 0.07  # m, the lower lip below the eye centres, for the sip target
    audio: Audio | None = None
    listen: Listen | None = None
    face: Face | None = None
    eyes: Eyes | None = None
    life: Life | None = None
    idle: bool = True  # the idle layer (5:4:17f): breath, weight shifts, head drift, finger micro-motion
    # A clip-driven character seated across from another keeps chest and head toward that partner (5:4:17l): the
    # clip's own turn survives up to these limits either side, beyond them it is cut back.
    clip_chest_yaw_deg: float = Field(default=15.0, ge=0, le=90)
    clip_head_yaw_deg: float = Field(default=25.0, ge=0, le=90)
    # With no actions, clip or listen of its own, a character listens to the one that moves (5:4:17d, 5:4:17l).
    auto_listen: bool = True


    @model_validator(mode="after")
    def _clip(self):
        if (self.motion == "clip") != (self.clip is not None):
            raise ValueError('a clip is given exactly when motion = "clip"')
        if self.cuts and self.clip is None:
            raise ValueError("clip cuts need the character's clip")
        if any(b.at < a.at for a, b in zip(self.cuts, self.cuts[1:])):
            raise ValueError("clip cuts go in shot order")
        if self.life is not None and (self.audio is None or self.face is None or self.eyes is None):
            raise ValueError("life needs the line's audio, its face curves and the eye layer")
        return self


class Action(_Strict):
    character: str
    action: Literal["rest_hands", "pick_up", "sip", "put_down"]
    prop: str | None = None
    hand: Literal["left", "right", "both"] = "right"
    grasp: str = "wrap"
    # Without times, a sip is read off the character's clip (5:4:17l): the whole pick-up, sip and put-down at the
    # clip's own timing, the contacts a correction on top of it.
    start: float | None = None
    end: float | None = None

    @model_validator(mode="after")
    def _span(self):
        if (self.start is None) != (self.end is None):
            raise ValueError(f"{self.action}: give both start and end, or neither (a sip timed by its clip)")
        if self.start is None:
            if self.action != "sip":
                raise ValueError(f"{self.action}: only a sip is timed by its clip; give start and end")
        elif self.end <= self.start:
            raise ValueError(f"{self.action}: end must be after start")
        if self.action != "rest_hands" and not self.prop:
            raise ValueError(f"{self.action}: needs a prop")
        return self


class ShotLight(_Strict):
    """A light of one shot only (5:4:17n): an area disc about one character's eyes, placed from where the shot's
    camera stands and lit on that character alone (light-linked), as a close-up's own key or rim over the
    room's light and the character rig of 5:4:7j."""
    character: str
    watts: float = Field(gt=0)
    kelvin: float | None = None
    color: str | None = None  # "#rrggbb", if no kelvin
    size: float = Field(default=0.5, gt=0)  # disc diameter, m
    distance: float = Field(default=1.2, gt=0)  # m from the point it aims at
    # degrees about the world's up from the camera's bearing as seen from the eyes, counter-clockwise from above
    azimuth_deg: float = 0.0
    elevation_deg: float = 0.0  # above the eyes
    lift: float = 0.0  # m above the eyes, the point it aims at


class Performance(_Strict):
    title: str = ""
    duration_s: float
    fps: int = 24
    table: str = "cafe_table"
    playblast: Playblast
    cameras: dict[str, Camera] = Field(default_factory=dict)  # shot cameras of this performance only (5:4:17i)
    lights: dict[str, ShotLight] = Field(default_factory=dict)  # lights of this shot only (5:4:17n)
    characters: dict[str, PerfCharacter]
    actions: list[Action] = Field(default_factory=list)

    @model_validator(mode="after")
    def _refs(self):
        for name, lt in self.lights.items():
            if lt.character not in self.characters:
                raise ValueError(f"light {name}: unknown character {lt.character}")
        for a in self.actions:
            if a.character not in self.characters:
                raise ValueError(f"action {a.action}: unknown character {a.character}")
            if a.end is not None and a.end > self.duration_s + 1e-9:
                raise ValueError(f"action {a.action} ends after the shot")
            if a.start is None and self.characters[a.character].motion != "clip":
                raise ValueError(f"{a.character}: a sip without times is read off a clip, but the character has none")
        for cid, c in self.characters.items():
            if c.listen is not None and (c.listen.watch not in self.characters or c.listen.watch == cid):
                raise ValueError(f"{cid}: listen.watch must be another character in the shot")
            if c.eyes is not None and c.eyes.look == cid:
                raise ValueError(f"{cid}: eyes.look must be another character or \"camera\"")
        return self


def cast_recipe(recipe: Recipe, perf: Performance) -> Recipe:
    """The scene recipe as this performance casts it (5:4:17i): a character's `candidate` replaces the scene's
    cast, and the performance's own cameras join the scene's. The lit stage's key follows the candidate's bytes
    (5:4:7j), so the swap builds its own lit stage and leaves the scene's untouched."""
    chars = dict(recipe.characters)
    for cid, c in perf.characters.items():
        if c.candidate and cid in chars:
            chars[cid] = chars[cid].model_copy(update={"candidate": c.candidate})
    return recipe.model_copy(update={"characters": chars, "cameras": {**recipe.cameras, **perf.cameras}})


def curves_path(scene: str, ref: str) -> Path:
    """Where a face-curve reference points: a cached speech stage by key (a unique prefix will do), or a file
    under the scene's speech/ folder."""
    for stage in ("speech", "capture"):  # the two face drivers (5:4:15e, 5:4:15o) cache the same curves.json
        if ref.startswith(f"{stage}:"):
            k = ref.split(":", 1)[1]
            hits = sorted(p for p in (cache.CACHE_DIR / "stages" / stage).glob(f"*/{k}*") if (p / ".done").exists())
            if len(hits) != 1:
                raise RecipeError(f"face curves {ref}: {len(hits)} cached {stage} stages match")
            return hits[0] / "curves.json"
    p = scene_dir(scene) / "speech" / ref
    if not p.exists():
        raise RecipeError(f"face curves {ref}: no {p}")
    return p


def perf_path(scene: str, shot: str) -> Path:
    return scene_dir(scene) / "performances" / f"{shot}.toml"


def load(scene: str, shot: str, recipe: Recipe | None = None) -> Performance:
    p = perf_path(scene, shot)
    if not p.exists():
        raise RecipeError(f"no performance {p}")
    try:
        perf = Performance.model_validate(tomllib.loads(p.read_text())["performance"])
    except (ValidationError, KeyError) as e:
        raise RecipeError(f"{p}: {e}") from e
    if recipe is not None:
        for cid in perf.characters:
            if cid not in recipe.characters:
                raise RecipeError(f"{p}: character {cid} is not in the scene")
        if perf.playblast.camera not in recipe.cameras and perf.playblast.camera not in perf.cameras:
            raise RecipeError(f"{p}: unknown camera {perf.playblast.camera}")
        for a in perf.actions:
            if a.prop and a.prop not in recipe.props:
                raise RecipeError(f"{p}: unknown prop {a.prop}")
        for cid, c in perf.characters.items():
            if c.audio is not None and not (scene_dir(scene) / "performances" / "audio" / c.audio.file).exists():
                raise RecipeError(f"{p}: {cid}: no audio {c.audio.file} under performances/audio/")
            if c.face is not None:
                cp = curves_path(scene, c.face.curves)
                d = json.loads(cp.read_text())
                if not {"fps", "names", "weights"} <= set(d):
                    raise RecipeError(f"{p}: {cid}: {cp} is not a curves file (fps, names, weights)")
            if c.eyes is not None and c.eyes.look not in (None, "camera") and c.eyes.look not in recipe.characters:
                raise RecipeError(f"{p}: {cid}: eyes.look {c.eyes.look} is not a character in the scene")
            if c.candidate:
                from .cache import candidate_path
                if not candidate_path(c.candidate).exists():
                    raise RecipeError(f"{p}: {cid}: candidate {c.candidate} is not in the local cache (run `studio cache pull`)")
            for clip in _clip_files(c):
                if not (scene_dir(scene) / "clips" / clip).exists():
                    raise RecipeError(f"{p}: {cid}: no clip {clip} under clips/")
            if c.listen and c.listen.cradles and c.listen.cradles not in recipe.props:
                raise RecipeError(f"{p}: {cid} cradles unknown prop {c.listen.cradles}")
    return perf


def _clip_files(c: PerfCharacter) -> list[str]:
    files = [c.clip] if c.clip else []
    return files + [k.clip for k in c.cuts if k.clip and k.clip not in files]


def contacts() -> dict:
    d = PRESETS_DIR / "contacts"
    return {f.stem: tomllib.loads(f.read_text()) for f in sorted(d.glob("*.toml"))}


def keys(recipe: Recipe, perf: Performance) -> tuple[str, str, str, str]:
    kl = cache.scene_keys(cast_recipe(recipe, perf))["scene"]["light"]
    clips = {f: hashlib.sha256((scene_dir(recipe.scene_id) / "clips" / f).read_bytes()).hexdigest()
             for c in perf.characters.values() for f in _clip_files(c)}
    faces = {cid: hashlib.sha256(curves_path(recipe.scene_id, c.face.curves).read_bytes()).hexdigest()
             for cid, c in perf.characters.items() if c.face}
    body = perf.model_dump(mode="json", exclude={"playblast": True, "cameras": True, "lights": True, "characters": {"__all__": {"audio"}}})
    stress = {cid: [stress_times(recipe.scene_id, c), phrase_times(recipe.scene_id, c)] for cid, c in perf.characters.items() if c.life}
    # the eye layer aims at the lens or cheats toward it (5:4:15i): then the bake depends on where the camera stands
    cam = perf.cameras.get(perf.playblast.camera) or recipe.cameras.get(perf.playblast.camera)
    at = ({"camera_at": list(cam.position)} if cam is not None and any(c.eyes and (c.eyes.cheat or c.eyes.look == "camera")
                                                                        for c in perf.characters.values()) else {})
    kb = cache.stage_key("perform", {"faces": faces, "performance": body, "contacts": contacts(), **({"stress": stress} if stress else {}), **at,
                                     "retarget": (PRESETS_DIR / "retarget" / "skeletons.toml").read_text(), "clips": clips,
                                     "code": cache._code_hash("perform.py", "retarget.py", "cast.py"),
                                     # the pure face layers the bake runs (5:4:15i, 5:4:15k, 5:4:15l)
                                     "face_code": hashlib.sha256(b"".join((Path(__file__).parent / "perform" / n).read_bytes()
                                                                          for n in ("eyes.py", "facecal.py", "life.py"))).hexdigest()[:16]}, [kl])
    pb = perf.playblast.model_dump(mode="json", exclude={"host"})  # the same frames whichever host renders
    if cam is not None:  # the camera is keyed where it stands, whether the performance or the scene holds it (5:4:17i)
        pb["at"] = cam.model_dump(mode="json")
    if perf.lights:  # the shot's own lights change the frames, not the bake (5:4:17n)
        pb["lights"] = {k: v.model_dump(mode="json") for k, v in perf.lights.items()}
    kp = cache.stage_key("playblast", pb, [kb])
    # the sound is mixed after the frames, so a change of audio or offset re-encodes without re-rendering
    audio = {cid: {**c.audio.model_dump(mode="json"), "sha256": hashlib.sha256(audio_path(recipe.scene_id, c.audio.file).read_bytes()).hexdigest()}
             for cid, c in perf.characters.items() if c.audio}
    km = cache.stage_key("mux", {"audio": audio, "fps": perf.fps, "seconds": perf.duration_s}, [kp])
    return kl, kb, kp, km


def stress_times(scene: str, c: PerfCharacter) -> list[list[float]]:
    """The line's stressed syllables (5:4:15l) as [shot time s, strength], found in its audio and placed
    where the audio plays."""
    from .perform import life, speech

    x, sr = speech.read_wav(audio_path(scene, c.audio.file))
    L = c.life
    return [[round(c.audio.start + t, 3), s] for t, s in life.stresses(x, sr, L.stress_gap_s, L.stress_share)]


def phrase_times(scene: str, c: PerfCharacter) -> list[list[float]]:
    """The line's phrases (5:4:15l) as [start, end] in shot time, found in its audio."""
    from .perform import life, speech

    x, sr = speech.read_wav(audio_path(scene, c.audio.file))
    return [[round(c.audio.start + a, 3), round(c.audio.start + b, 3)] for a, b in life.phrases(x, sr)]


LIPS_CLOSED_MM = 0.3  # a character's lips count as fully closed under this gap on its own mesh (5:4:18c)


def seal_closure(path: Path, face: Face) -> list[float]:
    """Per curve frame, how shut the speech model's own lips are (5:4:15j): 1 at or under `seal_closed_cm` of
    lip gap on its ARKit face (5:4:15f), 0 at or over `seal_open_cm`, smooth between."""
    import numpy as np

    from .perform import speech

    try:  # the lips of the Mark face of the model that baked the curves (v2.3 or v3.0, 5:4:15r), as speech.checks does
        m = speech.load_model(speech.curves_model(path))
    except FileNotFoundError as e:
        raise RecipeError(f"face.seal needs the speech model's files: {e}") from e
    fps, names, W = speech.load_curves(path)
    gap = m.lip_gap(np.stack([W[:, names.index(n)] for n in m.skin_names], axis=1))
    x = np.clip((face.seal_open_cm - gap) / (face.seal_open_cm - face.seal_closed_cm), 0.0, 1.0)
    return [round(float(v), 4) for v in x * x * (3 - 2 * x)]


def face_checks(scene: str, perf: Performance, cid: str, fc: dict) -> dict:
    """The face checks of 5:4:18a on the character's own mesh (5:4:18c): the lip gap at each listed M, B and P
    (the smallest within one frame of its time), the best lag (frames, positive = face late) of the mesh's
    lip gap against the line's loudness envelope, and blinks a minute (each rise of either lid past half shut)."""
    import numpy as np

    from .perform import speech

    c = perf.characters[cid]
    out: dict = {}
    blink = fc["blink"]
    n = sum(1 for a, b in zip([0.0] + blink, blink) if a < 0.5 <= b)
    out[f"blinks_{cid}"] = n
    out[f"blinks_per_minute_{cid}"] = round(n / perf.duration_s * 60.0, 1)
    gap = fc.get("lip_gap_mm")
    if not gap or c.face is None:
        return out
    out[f"rest_lip_gap_mm_{cid}"] = fc["rest_gap_mm"]
    # the bilabial times are seconds into the line: they sit where the line's audio plays, or where the curves
    # start when the shot carries no audio (5:4:18c)
    line_start = c.audio.start if c.audio is not None else c.face.start
    rows, outside = [], []
    for t, label in c.face.bilabials:
        f = round((line_start + t) * perf.fps)  # frame index from 0
        if not 0 <= f < len(gap):  # heard before or after the rendered shot: nothing on screen to measure
            outside.append(label)
            continue
        lo, hi = max(0, f - 1), min(len(gap), f + 2)
        k = lo + int(np.argmin(gap[lo:hi]))
        rows.append({"label": label, "time": t, "frame": k + 1, "gap_mm": gap[k], "closed": gap[k] < LIPS_CLOSED_MM})
    out[f"bilabials_{cid}"] = rows
    if outside:
        out[f"bilabials_outside_shot_{cid}"] = outside
    if c.audio is not None:
        x, sr = speech.read_wav(audio_path(scene, c.audio.file))
        line_s = len(x) / sr
        shift = int(round(c.audio.start * sr))
        x = np.concatenate([np.zeros(shift), x])[: int(perf.duration_s * sr)] if shift >= 0 else x[-shift:]
        env = speech.envelope(x, sr, perf.fps, len(gap))
        # within the line only, so the closed mouth before and after it does not dominate the correlation
        f0 = max(0, int(line_start * perf.fps))
        f1 = min(len(gap), f0 + int(line_s * perf.fps))
        out[f"mouth_lag_frames_{cid}"] = speech.best_lag(env[f0:f1], np.array(gap[f0:f1]))
    return out


def review_clip(src: Path, out: Path) -> None:
    """The take's review copy kept in the repository (5:4:18d): 1280 x 720 H.264 at CRF 30, AAC 96 kb/s,
    fast start."""
    out.parent.mkdir(parents=True, exist_ok=True)
    subprocess.run(["ffmpeg", "-y", "-loglevel", "error", "-i", str(src), "-vf", "scale=1280:720", "-c:v", "libx264",
                    "-preset", "slow", "-crf", "30", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "96k",
                    "-movflags", "+faststart", str(out)], check=True)


def audio_path(scene: str, name: str) -> Path:
    return scene_dir(scene) / "performances" / "audio" / name


def mux(frames: Path, fps: int, seconds: float, tracks: list[tuple[Path, float, float]], out: Path) -> None:
    """Encode the playblast frames to H.264 with the dialogue mixed in (5:4:17h): each track (wav, start s,
    gain dB) resampled to 48 kHz, delayed to its start (or its head trimmed when the start is negative), summed
    without normalising, padded with silence and cut to the shot; AAC at 192 kb/s."""
    cmd = ["ffmpeg", "-y", "-loglevel", "error", "-framerate", str(fps), "-i", str(frames / "f%04d.png")]
    for wav, _, _ in tracks:
        cmd += ["-i", str(wav)]
    v = ["-c:v", "libx264", "-pix_fmt", "yuv420p", "-crf", "20"]
    if tracks:
        chains = []
        for i, (_, start, gain) in enumerate(tracks, 1):
            shift = f"adelay=delays={round(start * 1000)}:all=1" if start >= 0 else f"atrim=start={-start},asetpts=PTS-STARTPTS"
            chains.append(f"[{i}:a]aresample=48000,aformat=channel_layouts=stereo,volume={gain}dB,{shift}[a{i}]")
        mix = "".join(f"[a{i}]" for i in range(1, len(tracks) + 1))
        chains.append(f"{mix}amix=inputs={len(tracks)}:normalize=0:duration=longest,apad[aout]")
        cmd += ["-filter_complex", ";".join(chains), "-map", "0:v", "-map", "[aout]", *v, "-c:a", "aac", "-b:a", "192k"]
    else:
        cmd += v
    cmd += ["-t", f"{seconds:.3f}", "-movflags", "+faststart", str(out)]
    subprocess.run(cmd, check=True)


def remote_playblast(host: str, rc: Recipe, pd: dict, baked: Path, d: Path, kp: str, quality: str) -> float | None:
    """The playblast's frames rendered on `host` into `d / "frames"` (5:4:17k); None, with the reason
    printed, when they must be rendered here instead."""
    from . import remote as R
    from .blender import perform as B

    if pd["playblast"].get("engine") != "cycles" or quality != "preview":
        print(f"playblast: only a Cycles preview renders on {host}; rendering here")
        return None
    try:
        h = R.host_config(host)
        R.check(h)
        print(f"playblast: rendering on {host} ({h['ssh']}, Blender {h['blender']})")
        deps, first, last = B.playblast_blend(rc, pd, baked, d / "render.blend", quality)
        return R.render(h, kp, d / "render.blend", deps, d / "frames", first, last)
    except R.HostError as e:
        print(f"playblast: render host {host} unavailable: {e}; rendering here")
        shutil.rmtree(d / "frames", ignore_errors=True)
        return None
    finally:
        for n in ("render.blend", "render.blend1", "remote_files.txt", "remote_job.json"):
            (d / n).unlink(missing_ok=True)


PLAYBLAST_QUALITIES = ("preview",)  # final playblasts are not wired (5:4:17h); none is keyed, so none may be served from cache


def run(recipe: Recipe, shot: str, quality: str, dry_run: bool, render_host: str | None = None) -> Path | None:
    # before any cache lookup: the playblast key holds no quality, so a final run would reuse a cached preview
    # and write it as a final take
    if quality not in PLAYBLAST_QUALITIES:
        raise RecipeError(f"--quality {quality} for performances is not wired yet; one of {', '.join(PLAYBLAST_QUALITIES)}")
    perf = load(recipe.scene_id, shot, recipe)
    kl, kb, kp, km = keys(recipe, perf)
    plan = [("light", kl), ("perform", kb), ("playblast", kp), ("mux", km)]
    for stage, k in plan:
        print(f"  {stage:<9} {k[:12]}  {'cached' if cache.has(stage, k) else 'run'}")
    if dry_run:
        return None
    from .takes import ensure_lit, next_take
    from .blender import perform as B

    rc = cast_recipe(recipe, perf)
    lit, timings = ensure_lit(rc)
    con = contacts()
    pd = perf.model_dump(mode="json")
    for cid, c in perf.characters.items():
        if c.face:
            pd["characters"][cid]["face"]["path"] = str(curves_path(recipe.scene_id, c.face.curves))
            if c.face.seal:
                pd["characters"][cid]["face"]["closure"] = seal_closure(curves_path(recipe.scene_id, c.face.curves), c.face)
        if c.life:
            pd["characters"][cid]["life"]["stress"] = stress_times(recipe.scene_id, c)
            pd["characters"][cid]["life"]["phrases"] = phrase_times(recipe.scene_id, c)
            print(f"perform: {cid} stresses at " + ", ".join(f"{t:.2f} ({v:.2f})" for t, v in pd["characters"][cid]["life"]["stress"]) + " s")
    if not cache.has("perform", kb):
        checks = B.bake(rc, pd, con, lit, cache.prepare("perform", kb) / "scene.blend")
        (cache.stage_dir("perform", kb) / "checks.toml").write_text(tomlkit.dumps(checks))
        cache.commit("perform", kb)
    checks = tomllib.loads((cache.stage_dir("perform", kb) / "checks.toml").read_text())
    if not cache.has("playblast", kp):
        d = cache.prepare("playblast", kp)
        baked = cache.stage_dir("perform", kb) / "scene.blend"
        host = render_host or perf.playblast.host
        spf = remote_playblast(host, rc, pd, baked, d, kp, quality) if host else None
        if spf is None:
            spf = B.playblast(rc, pd, baked, d / "frames", quality)
        else:
            (d / "host.txt").write_text(f"{host}\n")
        (d / "seconds.txt").write_text(f"{spf:.2f}\n")
        cache.commit("playblast", kp)
    if not cache.has("mux", km):
        m = cache.prepare("mux", km)
        tracks = [(audio_path(recipe.scene_id, c.audio.file), c.audio.start, c.audio.gain_db) for c in perf.characters.values() if c.audio]
        mux(cache.stage_dir("playblast", kp) / "frames", perf.fps, perf.duration_s, tracks, m / "playblast.mp4")
        cache.commit("mux", km)
    spf = float((cache.stage_dir("playblast", kp) / "seconds.txt").read_text())
    d = cache.stage_dir("mux", km)
    for cid, c in perf.characters.items():
        fp = cache.stage_dir("perform", kb) / f"face_{cid}.json"
        if fp.exists():
            checks.update(face_checks(recipe.scene_id, perf, cid, json.loads(fp.read_text())))
    take = next_take(recipe.scene_id)
    shutil.copy(recipe_path(recipe.scene_id), take / "recipe.toml")
    shutil.copy(perf_path(recipe.scene_id, shot), take / "performance.toml")
    shutil.copy(scene_dir(recipe.scene_id) / "scene.lock", take / "scene.lock")
    (take / "cameras").mkdir()
    shutil.copy(d / "playblast.mp4", take / "cameras" / "playblast.mp4")
    if any(c.audio for c in perf.characters.values()):  # a speech take keeps a small review copy (5:4:18d)
        review_clip(take / "cameras" / "playblast.mp4", take / "review" / "clip.mp4")
    tol = con["table"]["penetration_tol"]
    verdict = {
        "no_penetration": max(checks[k] for k in ("hand_table_mm", "forearm_table_mm", "prop_table_mm", "hand_prop_mm", "prop_head_mm")) <= tol,
        "contact_drift_under_5mm": checks["contact_drift_mm"] < 5.0,
        "seated_drift_under_10mm": max(checks["pelvis_drift_mm"], checks["feet_drift_mm"]) < 10.0,
        "no_self_penetration": checks.get("arm_body_mm", 0.0) <= 5.0,  # hands and forearms against the own body (5:4:17l)
        # a hand at the face rests on the skin, neither short of it nor in it (5:4:17m)
        "hand_on_face": checks.get("hand_face_mm", 0.0) <= 3.0 and checks.get("face_gap_mm", 0.0) <= 5.0,
    }
    for cid in perf.characters:  # the face checks of 5:4:18a, measured on the character's own mesh (5:4:18c)
        if f"bilabials_{cid}" in checks:
            verdict[f"lips_closed_on_mbp_{cid}"] = all(r["closed"] for r in checks[f"bilabials_{cid}"])
        if f"mouth_lag_frames_{cid}" in checks:
            verdict[f"mouth_within_one_frame_{cid}"] = abs(checks[f"mouth_lag_frames_{cid}"]) <= 1
        if f"blinks_per_minute_{cid}" in checks:
            verdict[f"blinks_12_to_20_per_minute_{cid}"] = 12.0 <= checks[f"blinks_per_minute_{cid}"] <= 20.0
        if checks.get(f"head_pitch_limit_deg_{cid}") is not None and f"head_pitch_aim_max_deg_{cid}" in checks:
            # the head's aim within its pitch limit (5:4:15i)
            verdict[f"head_pitch_within_limit_{cid}"] = checks[f"head_pitch_aim_max_deg_{cid}"] <= checks[f"head_pitch_limit_deg_{cid}"] + 0.1
    meta = tomlkit.document()
    meta["kind"] = "performance"
    meta["shot"] = shot
    meta["quality"] = quality
    meta["seconds_per_frame"] = spf
    hp = cache.stage_dir("playblast", kp) / "host.txt"
    meta["render_host"] = hp.read_text().strip() if hp.exists() else "local"
    meta["checks"] = checks
    meta["passes"] = verdict
    (take / "take.toml").write_text(tomlkit.dumps(meta))
    frames = sorted((cache.stage_dir("playblast", kp) / "frames").glob("f*.png"))
    pick = [frames[round(i * (len(frames) - 1) / 7)] for i in range(8)]
    ims = [Image.open(p).convert("RGB").resize((480, 270)) for p in pick]
    sheet = Image.new("RGB", (480 * 4, 270 * 2))
    for i, im in enumerate(ims):
        sheet.paste(im, ((i % 4) * 480, (i // 4) * 270))
    sheet.save(take / "contact.jpg", quality=85)
    print(f"take {take.name}: {take / 'cameras' / 'playblast.mp4'}")
    for k, v in checks.items():
        print(f"  {k}: {v}")
    for k, v in verdict.items():
        print(f"  {k}: {'pass' if v else 'FAIL'}")
    return take


def calibrate_face(recipe: Recipe, shot: str, cid: str, write: bool) -> dict:
    """`studio calibrate-face` (5:4:15k): measure the character's animation head as this performance casts
    it against the speech model's reference face, fit a gain per control, print them with the line's
    aperture on both faces, and with `write` put them in the performance's `face.gains`. The head's
    controls are exported once per candidate's bytes (stage `facecal`)."""
    import numpy as np

    from .perform import facecal as F
    from .perform import speech

    perf = load(recipe.scene_id, shot, recipe)
    c = perf.characters.get(cid)
    if c is None or c.face is None:
        raise RecipeError(f"{shot}: {cid} has no face curves to calibrate for")
    cand = cast_recipe(recipe, perf).characters[cid].candidate
    if not cand:
        raise RecipeError(f"{shot}: {cid} is not cast as a look-dev candidate (an animation head, 5:4:15g)")
    src = cache.candidate_path(cand)
    if not src.exists():
        raise RecipeError(f"candidate {cand} is not in the local cache")
    key = cache.stage_key("facecal", {"candidate": cache.candidate_sha256(cand), "code": cache._code_hash("facecal.py")})
    npz = cache.stage_dir("facecal", key) / "head.npz"
    if not cache.has("facecal", key):
        from .blender import facecal as BF

        info = BF.export(src, cache.prepare("facecal", key) / "head.npz")
        cache.commit("facecal", key)
        print(f"calibrate-face: exported {cand} {info}")
    model = speech.Audio2Face()
    mark, rig = F.mark_face(model), F.rig_face(npz, cand)
    fps, names, W = speech.load_curves(curves_path(recipe.scene_id, c.face.curves))
    top = {n: float(W[:, i].max()) for i, n in enumerate(names)}
    cal = F.calibrate(mark, rig, top)
    gains = F.gains_table(cal)
    print(f"calibrate-face: {cand} against {mark.name} (inter-ocular {rig.iod:.4f} and {mark.iod:.3f} in each face's units)")
    print(F.report(cal))
    frames = [{n: float(W[f, i]) for i, n in enumerate(names)} for f in range(len(W))]
    each = gains
    gains, f = F.trim_jaw(mark, rig, frames, gains)
    print(f"  jawOpen trimmed x{f:.3f} so the whole line opens the mouth as far as on the model: jawOpen {gains.get('jawOpen')}")
    for label, g in (("without gains", None), ("with each control's gain", each), ("with the trimmed gains", gains)):
        a, b = F.line_aperture(mark, rig, frames, g)
        sel = a > 0.03
        print(f"  the line's aperture on {cand} {label}: median {float(np.median(b[sel] / a[sel])):.2f} of the model's on open frames, "
              f"peak {b.max():.3f} against {a.max():.3f} inter-ocular")
    if write:
        p = perf_path(recipe.scene_id, shot)
        doc = tomlkit.parse(p.read_text())
        t = tomlkit.table()
        t.add(tomlkit.comment(f"written by `studio calibrate-face` against {cand} (5:4:15k): gain, or [gain, exponent]"))
        for k, v in gains.items():
            t[k] = v
        t.add(tomlkit.nl())
        face = doc["performance"]["characters"][cid]["face"]
        if "gains" in face:
            del face["gains"]
        face["gains"] = t
        p.write_text(tomlkit.dumps(doc))
        print(f"calibrate-face: wrote {len(gains)} gains to {p}")
    return gains
