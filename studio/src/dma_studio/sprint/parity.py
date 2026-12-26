"""Identity parity gate for the animation heads against the cast stills head.

Implements 5:4:15u. The animation head and the stills head are each rendered at rest on the look-dev stage of
5:4:7d (Cycles, the same lights, 85 mm face close-ups from the front and at a three-quarter turn), MediaPipe's
Face Landmarker (the capture model of 5:4:15o) finds the same face landmarks on both front renders, and the
face's proportions are compared as ratios: eye width / face width, inter-ocular / face width, face height /
face width and eye opening height / face width. The gate passes when every ratio is within `TOL` of the stills
head's and the side-by-side sheet (`look/lookdev/<cid>/parity_<head>_vs_<cast>.jpg`, ratio table printed on it)
passes the by-eye check of 5:4:15u. The renders run in their own `bpy` process
(`python -m dma_studio.sprint.parity shoot <params.json>`).

    uv run python -m dma_studio.sprint.parity --cid ada ada_wrap10 B_parts10

Implements 5:4:15x with `--scene <shot>`: both heads cast in turn into the performance's scene (the same seat, each
its own lit stage) and rendered at rest from the performance's camera with the playblast's Cycles set-up, MetalRT
off as on the render host, the ratios measured on the head's crop (`python -m dma_studio.sprint.parity
scene_shoot <params.json>` in its own `bpy` process).

    uv run python -m dma_studio.sprint.parity --cid bram --scene bram_speech1 bram_wrap8 bram_B2d
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

TOL = 0.03
VIEWS = {"front": 0.0, "q34": 35.0, "q34r": -35.0}  # a three-quarter from each side (5:4:15z)
SIZE = (900, 1100)
# MediaPipe face mesh indices: eye corners (outer, inner), lids (upper, lower), cheek extremes, forehead and chin
EYE_R, EYE_L = (33, 133), (263, 362)
LID_R, LID_L = (159, 145), (386, 374)
CHEEKS, BROW_TOP, CHIN = (234, 454), 10, 152
RATIOS = ("eye_w/face_w", "iod/face_w", "face_h/face_w", "eye_open/face_w")


def shoot(params: dict) -> dict:
    """bpy: render one candidate's face close-ups (front and three-quarter) on the look-dev stage."""
    import bpy
    from mathutils import Vector

    from ..blender import lookdev as L
    from ..cache import gpu_lock
    from ..blender import prims as P

    out = {}
    for view, turn in VIEWS.items():
        P.reset()
        objs = L._load(Path(params["src"]))
        for o in objs:  # a pose on the head and its parts (e.g. rest_smile, the sculpt's own smile)
            kb_ = o.data.shape_keys.key_blocks if o.type == "MESH" and o.data.shape_keys else {}
            for k, v in (params.get("keys") or {}).items():
                if k in kb_:
                    kb_[k].value = float(v)
        lo, hi = L._normalise(objs, params["height"], turn)
        L._stage(params["height"])
        sc = bpy.context.scene
        sc.render.engine = "CYCLES"
        sc.cycles.device = "CPU" if params.get("cpu") else "GPU"
        if not params.get("cpu"):
            prefs = bpy.context.preferences.addons["cycles"].preferences
            try:
                prefs.compute_device_type = "METAL"
                prefs.get_devices()
                for dv in prefs.devices:
                    dv.use = True
            except Exception:
                sc.cycles.device = "CPU"
        sc.cycles.samples = params["samples"]
        sc.cycles.use_denoising = True
        sc.view_settings.view_transform = "Khronos PBR Neutral"
        sc.view_settings.look = "None"
        sc.render.image_settings.file_format = "PNG"
        head_h = params["height"] / 7.5
        # the face: the front-most skin around eye height (the hair's top less 0.55 head heights)
        tz = hi.z - head_h * 0.62
        tgt = Vector((0.0, lo.y + 0.1, tz))
        dist = 1.1
        cam = L._camera(view, tgt + Vector((0.0, -dist, 0.0)), tgt, 85)
        cam.data.dof.use_dof = False
        sc.camera = cam
        sc.render.resolution_x, sc.render.resolution_y = SIZE
        f = Path(params["out_dir"]) / f"{view}.png"
        sc.render.filepath = str(f)
        with gpu_lock():  # one GPU render at a time (another job's render ran it out of memory)
            bpy.ops.render.render(write_still=True)
        out[view] = str(f)
    return out


def _candidate(cid: str, nm: str) -> str:
    """A candidate reference from a head's name: `<cid>_wrap/<nm>` for an animation head, else `<cid>_B/<nm>`."""
    return nm if "/" in nm else (f"{cid}_wrap/{nm}" if "_wrap" in nm else f"{cid}_B/{nm}")


def _scene_recipe(shot: str, cid: str, candidate: str):
    """The scene as the performance `shot` casts it (5:4:17i), with `cid` cast as `candidate` (5:4:15x)."""
    from .. import performance as PF
    from ..recipe import load
    from .wrap import SCENE

    recipe = load(SCENE)
    perf = PF.load(recipe.scene_id, shot, recipe)
    rc = PF.cast_recipe(recipe, perf)
    chars = dict(rc.characters)
    chars[cid] = chars[cid].model_copy(update={"candidate": candidate})
    return rc.model_copy(update={"characters": chars}), perf


def _eyes_home(objs, src: Path) -> list[float]:
    """Turn each eye (ball and cornea, about the ball's centre) back to its candidate's own rotation in its parent's
    frame, so it looks along the head (5:4:15x); returns the angles turned (degrees)."""
    import math

    import bpy
    from mathutils import Matrix, Vector

    eyes = [o for o in objs if o.type == "MESH" and o.name.split(".")[0].startswith("eye_")]
    want = {o.name.split(".")[0] for o in eyes}
    with bpy.data.libraries.load(str(src), link=False) as (df, dt):
        dt.objects = [n for n in df.objects if n.split(".")[0] in want]
    rest = {o.name.split(".")[0]: o.matrix_basis.to_3x3().normalized() for o in dt.objects if o is not None}
    for o in dt.objects:
        if o is not None:
            bpy.data.objects.remove(o)
    turned = []
    for side in ("L", "R"):
        group = [o for o in eyes if o.name.split(".")[0].startswith(f"eye_{side}_") and o.name.split(".")[0] in rest]
        ball = next((o for o in group if "ball" in o.name), None)
        if ball is None:
            continue
        c = ball.matrix_world @ (sum((Vector(b) for b in ball.bound_box), Vector()) / 8)
        par = (ball.parent.matrix_world if ball.parent else Matrix.Identity(4)) @ ball.matrix_parent_inverse
        now = ball.matrix_world.to_3x3().normalized()
        home = (par.to_3x3() @ rest[ball.name.split(".")[0]]).normalized()
        d = (home @ now.inverted()).to_quaternion()
        turned.append(round(math.degrees(d.angle), 2))
        r = Matrix.Translation(c) @ d.to_matrix().to_4x4() @ Matrix.Translation(-c)
        for o in group:
            o.matrix_world = r @ o.matrix_world
    bpy.context.view_layer.update()
    return turned


def scene_shoot(params: dict) -> dict:
    """bpy: cast one candidate into the shot's scene and render it at rest from the shot's camera as its playblast
    renders (5:4:15x); returns the frame, the head's crop box in it (pixels, top-left origin) and what was done."""
    import math

    import bpy
    from bpy_extras.object_utils import world_to_camera_view
    from mathutils import Vector

    from ..blender import perform as B
    from ..cache import candidate_path
    from ..takes import ensure_lit

    cid = params["cid"]
    rc, perf = _scene_recipe(params["shot"], cid, params["candidate"])
    lit, _ = ensure_lit(rc)
    sc, lock = B._playblast_scene(rc, perf.model_dump(mode="json"), lit, "preview")
    prefs = bpy.context.preferences.addons["cycles"].preferences
    if hasattr(prefs, "metalrt"):
        prefs.metalrt = "OFF"  # as the render host renders (5:4:17k)
    if params.get("cpu"):
        sc.cycles.device = "CPU"
    objs = [o for o in sc.objects if o.get("dma_path") == f"characters.{cid}"]
    for o in objs:  # a pose on the head and its parts, as on the look-dev stage
        kb_ = o.data.shape_keys.key_blocks if o.type == "MESH" and o.data.shape_keys else {}
        for k, v in (params.get("keys") or {}).items():
            if k in kb_:
                kb_[k].value = float(v)
    turned = _eyes_home(objs, candidate_path(params["candidate"]))
    sc.frame_set(sc.frame_start)
    bpy.context.view_layer.update()
    if params.get("orbit"):  # the shot's camera swung about the eyes' midpoint, about the vertical (5:4:15z)
        from mathutils import Matrix

        eb = [o for o in objs if o.type == "MESH" and o.name.split(".")[0].startswith("eye_") and "ball" in o.name]
        c = sum((o.matrix_world.translation for o in eb), Vector()) / len(eb)
        r = Matrix.Translation(c) @ Matrix.Rotation(math.radians(float(params["orbit"])), 4, "Z") @ Matrix.Translation(-c)
        sc.camera.matrix_world = r @ sc.camera.matrix_world
        bpy.context.view_layer.update()
    head = next(o for o in objs if o.type == "MESH" and o.name.split(".")[0] == "head")
    uv = [world_to_camera_view(sc, sc.camera, head.matrix_world @ Vector(b)) for b in head.bound_box]
    W, H = sc.render.resolution_x, sc.render.resolution_y
    pad = 0.06 * H
    box = [max(0, int(min(u.x for u in uv) * W - pad)), max(0, int((1 - max(u.y for u in uv)) * H - pad)),
           min(W, int(max(u.x for u in uv) * W + pad)), min(H, int((1 - min(u.y for u in uv)) * H + pad))]
    f = Path(params["out_dir"]) / "frame.png"
    sc.render.filepath = str(f)
    with lock:
        bpy.ops.render.render(write_still=True)
    return {"frame": str(f), "box": box, "lit": str(lit), "eyes_turned_deg": turned, "device": sc.cycles.device,
            "samples": sc.cycles.samples, "metalrt": getattr(prefs, "metalrt", None)}


def _landmarks(lm, im) -> "np.ndarray | None":
    import mediapipe as mp
    import numpy as np

    a = np.ascontiguousarray(np.asarray(im.convert("RGB")))
    r = lm.detect(mp.Image(image_format=mp.ImageFormat.SRGB, data=a))
    if not r.face_landmarks:
        return None
    return np.array([[q.x * im.width, q.y * im.height] for q in r.face_landmarks[0]])


def measure(img: Path) -> dict | None:
    """Face ratios on one front render (MediaPipe Face Landmarker, image mode), each the median over the image and
    eight crops of it (shifted and scaled: one pass moved a ratio by 1 to 2% between two renders of the same
    face); None when no face is found."""
    import numpy as np
    from mediapipe.tasks.python import BaseOptions
    from mediapipe.tasks.python.vision import FaceLandmarker, FaceLandmarkerOptions
    from PIL import Image

    from ..recipe import STUDIO_ROOT

    model = STUDIO_ROOT / ".cache" / "downloads" / "face_landmarker" / "face_landmarker.task"
    im = Image.open(img).convert("RGB")
    w, h = im.size
    crops = [(0, 0, w, h)] + [(int(dx * w), int(dy * h), int(dx * w + f * w), int(dy * h + f * h))
                              for f, dx, dy in ((0.9, 0.0, 0.0), (0.9, 0.1, 0.0), (0.9, 0.0, 0.1), (0.9, 0.1, 0.1), (0.8, 0.1, 0.05),
                                                (0.8, 0.05, 0.1), (0.85, 0.075, 0.075), (0.75, 0.125, 0.1))]
    rows, pts = [], None
    with FaceLandmarker.create_from_options(FaceLandmarkerOptions(base_options=BaseOptions(model_asset_path=str(model)), num_faces=1)) as lm:
        for c in crops:
            p = _landmarks(lm, im.crop(c))
            if p is None:
                continue
            p = p + np.array(c[:2])
            if pts is None:
                pts = p

            def d(a, b):
                return float(np.linalg.norm(p[a] - p[b]))

            face_w = d(*CHEEKS)
            rows.append([(d(*EYE_R) + d(*EYE_L)) / 2, float(np.linalg.norm(p[list(EYE_R)].mean(0) - p[list(EYE_L)].mean(0))), d(BROW_TOP, CHIN),
                         (d(*LID_R) + d(*LID_L)) / 2, face_w])
    if not rows:
        return None
    R = np.array(rows)
    eye_w, iod, face_h, eye_open, face_w = (float(v) for v in np.median(R, axis=0))
    rat = R[:, :4] / R[:, 4:5]
    return {"eye_w/face_w": eye_w / face_w, "iod/face_w": iod / face_w, "face_h/face_w": face_h / face_w, "eye_open/face_w": eye_open / face_w,
            "spread": {k: round(float(rat[:, i].std() / rat[:, i].mean()), 4) for i, k in enumerate(RATIOS)}, "n": len(rows),
            "px": {"face_w": round(face_w, 1), "eye_w": round(eye_w, 1), "iod": round(iod, 1), "face_h": round(face_h, 1), "eye_open": round(eye_open, 1)},
            "points": pts[[*EYE_R, *EYE_L, *LID_R, *LID_L, *CHEEKS, BROW_TOP, CHIN]].round(1).tolist()}


def compare(m: dict, ref: dict) -> dict:
    """Per ratio: the head's, the cast head's, the relative difference and whether it is within TOL."""
    out = {}
    for k in RATIOS:
        rel = m[k] / ref[k] - 1
        out[k] = {"head": round(float(m[k]), 4), "cast": round(float(ref[k]), 4), "diff": round(float(rel), 4), "ok": bool(abs(rel) <= TOL)}
    return out


def sheet(cid: str, head: str, cast: str, imgs: dict, ms: dict, table: dict, out: Path) -> Path:
    """Front and three-quarter of both heads side by side, landmarks dotted on the fronts, ratio table below."""
    from PIL import Image, ImageDraw

    from ..fidelity import _font

    cw, ch = 450, 550
    pad, top = 12, 60
    rows = len(table) + 2
    W = pad + 6 * (cw + pad)
    H = top + ch + 40 + rows * 30 + pad
    S = Image.new("RGB", (W, H), (22, 22, 22))
    dr = ImageDraw.Draw(S)
    short = {head: head.split("+")[0] + (" (posed)" if "+" in head else ""), cast: cast}
    ok = all(v["ok"] for v in table.values())
    dr.text((pad, 16), f"{cid}: {short[head]} (animation head) vs {cast} (cast stills head), look-dev stage, Cycles 85 mm (5:4:15u) - "
            f"ratios {'PASS' if ok else 'FAIL'} at {TOL:.0%}", fill=(235, 235, 235), font=_font(20))
    if "+" in head:
        dr.text((pad, 40), "pose: " + ", ".join(head.split("+")[1:]), fill=(200, 200, 200), font=_font(16))
    for j, (nm, view) in enumerate([(head, "front"), (cast, "front"), (head, "q34"), (cast, "q34"), (head, "q34r"), (cast, "q34r")]):
        im = Image.open(imgs[nm][view]).convert("RGB")
        sx, sy = cw / im.width, ch / im.height
        im = im.resize((cw, ch), Image.LANCZOS)
        x0 = pad + j * (cw + pad)
        S.paste(im, (x0, top))
        if view == "front" and ms.get(nm):
            for px, py in ms[nm]["points"]:
                dr.ellipse([x0 + px * sx - 2, top + py * sy - 2, x0 + px * sx + 2, top + py * sy + 2], fill=(255, 220, 0))
        dr.text((x0 + 6, top + ch + 6), f"{short[nm]} {dict(front='front', q34='3/4', q34r='3/4 other side')[view]}", fill=(240, 240, 240), font=_font(20))
    y = top + ch + 40
    cols = (pad, pad + 220, pad + 470, pad + 640, pad + 760)
    for x, t in zip(cols, ("ratio", short[head], cast, "diff", f"within {TOL:.0%}")):
        dr.text((x, y), t, fill=(200, 200, 200), font=_font(20))
    for k, v in table.items():
        y += 30
        for x, t in zip(cols, (k, f"{v['head']:.4f}", f"{v['cast']:.4f}", f"{v['diff']:+.1%}", "yes" if v["ok"] else "NO")):
            dr.text((x, y), t, fill=(150, 230, 150) if v["ok"] else (240, 120, 110), font=_font(20))
    out.parent.mkdir(parents=True, exist_ok=True)
    S.save(out, quality=90)
    return out


def scene_render_config(rc, perf) -> dict:
    """Everything a shot's frames are made from besides the head's pose (5:4:15x): the lit stage's key, the
    playblast table without its host, the camera wherever it is declared, the shot's own lights (5:4:17n) and the
    playblast code. A cached in-scene render is reused only while this is unchanged."""
    from .. import cache

    cam = perf.cameras.get(perf.playblast.camera) or rc.cameras.get(perf.playblast.camera)
    return {"light_key": cache.scene_keys(rc)["scene"]["light"],
            "playblast": perf.playblast.model_dump(mode="json", exclude={"host"}),
            "camera": cam.model_dump(mode="json") if cam is not None else None,
            "lights": {k: v.model_dump(mode="json") for k, v in sorted(perf.lights.items())},
            "code": cache._code_hash("perform.py")}


def scene_sheet(cid: str, shot: str, head: str, cast: str, shots: dict, ms: dict, table: dict, out: Path) -> Path:
    """Both heads' crops (landmarks dotted) and whole frames from the shot's camera side by side, ratio table below."""
    from PIL import Image, ImageDraw

    from ..fidelity import _font

    cw, ch = 440, 560
    fw = 2 * cw + 12
    fh = round(fw * 9 / 16)
    pad, top = 12, 60
    W = pad + 2 * (cw + pad) + fw + pad
    H = top + max(ch, 2 * fh + 60) + 40 + (len(table) + 2) * 30 + pad
    S = Image.new("RGB", (W, H), (22, 22, 22))
    dr = ImageDraw.Draw(S)
    short = {head: head.split("+")[0] + (" (posed)" if "+" in head else ""), cast: cast}
    ok = all(v["ok"] for v in table.values())
    dr.text((pad, 16), f"{cid}: {short[head]} vs {cast} in the scene, shot {shot}, its camera and playblast Cycles set-up (5:4:15x) - "
            f"ratios {'PASS' if ok else 'FAIL'} at {TOL:.0%}", fill=(235, 235, 235), font=_font(20))
    dr.text((pad, 40), "at rest: cast pose and gaze, eyes along the head" + ("; pose: " + ", ".join(head.split("+")[1:]) if "+" in head else ""),
            fill=(200, 200, 200), font=_font(16))
    for j, nm in enumerate((head, cast)):
        im = Image.open(shots[nm]["crop"]).convert("RGB")
        sc_ = min(cw / im.width, ch / im.height)
        im2 = im.resize((round(im.width * sc_), round(im.height * sc_)), Image.LANCZOS)
        x0 = pad + j * (cw + pad)
        S.paste(im2, (x0, top))
        for px, py in ms[nm]["points"]:
            dr.ellipse([x0 + px * sc_ - 2, top + py * sc_ - 2, x0 + px * sc_ + 2, top + py * sc_ + 2], fill=(255, 220, 0))
        dr.text((x0 + 6, top + ch + 6), short[nm], fill=(240, 240, 240), font=_font(20))
        fr = Image.open(shots[nm]["frame"]).convert("RGB").resize((fw, fh), Image.LANCZOS)
        y0 = top + j * (fh + 30)
        S.paste(fr, (pad + 2 * (cw + pad), y0))
        dr.text((pad + 2 * (cw + pad) + 6, y0 + fh + 4), f"{short[nm]}: whole frame", fill=(240, 240, 240), font=_font(18))
    y = top + max(ch, 2 * fh + 30) + 40
    cols = (pad, pad + 220, pad + 470, pad + 640, pad + 760)
    for x, t in zip(cols, ("ratio", short[head], cast, "diff", f"within {TOL:.0%}")):
        dr.text((x, y), t, fill=(200, 200, 200), font=_font(20))
    for k, v in table.items():
        y += 30
        for x, t in zip(cols, (k, f"{v['head']:.4f}", f"{v['cast']:.4f}", f"{v['diff']:+.1%}", "yes" if v["ok"] else "NO")):
            dr.text((x, y), t, fill=(150, 230, 150) if v["ok"] else (240, 120, 110), font=_font(20))
    S = S.crop((0, 0, W, y + 30 + pad))
    out.parent.mkdir(parents=True, exist_ok=True)
    S.save(out, quality=90)
    return out


def run_scene(cid: str, shot: str, head: str, cast: str, cpu: bool = False, keys: dict | None = None, orbit: float | None = None) -> dict:
    """5:4:15x: render, measure and compare `head` (posed by `keys`) against `cast`, each cast into `shot`'s scene;
    `orbit` swings the shot's camera that many degrees about the eyes (5:4:15z: a three-quarter in the scene's light)."""
    from PIL import Image

    from .. import cache, fidelity
    from .wrap import STUDIO

    tag = head + "".join(f"+{k}{v:g}" for k, v in (keys or {}).items())
    shots, ms = {}, {}
    root = None
    sub = f"scene_{shot}" + (f"_orbit{orbit:+g}" if orbit else "")
    for nm in (head, cast):
        rc, perf = _scene_recipe(shot, cid, _candidate(cid, nm))
        root = fidelity.lookdev_dir(rc, cid)
        od = root / "parity" / sub / (tag if nm == head else nm)
        od.mkdir(parents=True, exist_ok=True)
        params = {"cid": cid, "shot": shot, "candidate": _candidate(cid, nm), "keys": keys if nm == head else None, "out_dir": str(od),
                  "cpu": cpu, "orbit": orbit, "render": scene_render_config(rc, perf)}
        pf, rf = od / "scene_params.json", od / "scene_shot.json"
        same = pf.exists() and json.loads(pf.read_text()) == params and rf.exists() and (od / "frame.png").exists()
        if not same:
            pf.write_text(json.dumps(params))
            r = subprocess.run([sys.executable, "-m", "dma_studio.sprint.parity", "scene_shoot", str(pf)], cwd=STUDIO, capture_output=True, text=True)
            (od / "shoot.log").write_text(r.stdout[-20000:] + "\n--- stderr\n" + r.stderr[-20000:])
            line = next((ln for ln in r.stdout.splitlines() if ln.startswith("PARITY ")), None)
            if r.returncode or line is None:
                raise SystemExit(f"parity: scene render of {nm} failed (log in {od})")
            rf.write_text(line[len("PARITY "):])
        got = json.loads(rf.read_text())
        im = Image.open(got["frame"]).convert("RGB").crop(tuple(got["box"]))
        im = im.resize((im.width * 2, im.height * 2), Image.LANCZOS)
        im.save(od / "crop.png")
        shots[nm] = {"frame": got["frame"], "crop": str(od / "crop.png"), "eyes_turned_deg": got["eyes_turned_deg"]}
        ms[nm] = measure(od / "crop.png")
        if ms[nm] is None:
            raise SystemExit(f"parity: no face found on {od / 'crop.png'}")
    table = compare(ms[head], ms[cast])
    shots[tag], ms[tag] = shots.pop(head), ms.pop(head)
    out = root / f"scene_parity_{tag}_vs_{cast}_{shot}{f'_orbit{orbit:+g}' if orbit else ''}.jpg"
    scene_sheet(cid, shot + (f", camera orbited {orbit:+g} deg" if orbit else ""), tag, cast, shots, ms, table, out)
    res = {"sheet": str(out), "ratios": table, "px": {k: v["px"] for k, v in ms.items()}, "spread": {k: v["spread"] for k, v in ms.items()},
           "eyes_turned_deg": {k: v["eyes_turned_deg"] for k, v in shots.items()}, "pass": all(v["ok"] for v in table.values())}
    (root / "parity" / sub / f"{tag}_vs_{cast}.json").write_text(json.dumps(res, indent=2))
    return res


def run(cid: str, head: str, cast: str, samples: int = 64, cpu: bool = False, out_name: str | None = None, keys: dict | None = None) -> dict:
    """Render, measure and compare `head` (posed by `keys`, shape key values on it and its parts) against `cast`."""
    from .. import cache, fidelity
    from ..recipe import load
    from .wrap import SCENE, STUDIO

    recipe = load(SCENE)
    root = fidelity.lookdev_dir(recipe, cid)
    imgs, ms = {}, {}
    tag = head + "".join(f"+{k}{v:g}" for k, v in (keys or {}).items())
    for nm in (head, cast):
        src = cache.candidate_path(f"{cid}_wrap/{nm}" if "_wrap" in nm else f"{cid}_B/{nm}") if "/" not in nm else cache.candidate_path(nm)
        od = root / "parity" / (tag if nm == head else nm)
        od.mkdir(parents=True, exist_ok=True)
        pf = od / "shoot_params.json"
        pf.write_text(json.dumps({"src": str(src), "height": recipe.characters[cid].height, "samples": samples, "out_dir": str(od), "cpu": cpu,
                                  "keys": keys if nm == head else None}))
        if not all((od / f"{v}.png").exists() for v in VIEWS):
            r = subprocess.run([sys.executable, "-m", "dma_studio.sprint.parity", "shoot", str(pf)], cwd=STUDIO, capture_output=True, text=True)
            (od / "shoot.log").write_text(r.stdout[-20000:] + "\n--- stderr\n" + r.stderr[-20000:])
            if r.returncode:
                raise SystemExit(f"parity: render of {nm} failed (log in {od})")
        imgs[nm] = {v: od / f"{v}.png" for v in VIEWS}
        ms[nm] = measure(imgs[nm]["front"])
        if ms[nm] is None:
            raise SystemExit(f"parity: no face found on {imgs[nm]['front']}")
    table = compare(ms[head], ms[cast])
    out = root / (out_name or f"parity_{tag}_vs_{cast}.jpg")
    imgs[tag], ms[tag] = imgs.pop(head), ms.pop(head)
    sheet(cid, tag, cast, imgs, ms, table, out)
    res = {"sheet": str(out), "ratios": table, "px": {k: v["px"] for k, v in ms.items()}, "spread": {k: v["spread"] for k, v in ms.items()}, "pass": all(v["ok"] for v in table.values())}
    (root / "parity" / f"{tag}_vs_{cast}.json").write_text(json.dumps(res, indent=2))
    return res


def main(argv: list[str] | None = None) -> int:
    argv = sys.argv[1:] if argv is None else argv
    if argv and argv[0] == "shoot":
        print("PARITY " + json.dumps(shoot(json.loads(Path(argv[1]).read_text()))))
        return 0
    if argv and argv[0] == "scene_shoot":
        print("PARITY " + json.dumps(scene_shoot(json.loads(Path(argv[1]).read_text()))), flush=True)
        return 0
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument("head", help="the animation head candidate (e.g. ada_wrap10)")
    ap.add_argument("cast", help="the cast stills head candidate (e.g. B_parts10)")
    ap.add_argument("--cid", default="ada")
    ap.add_argument("--samples", type=int, default=64)
    ap.add_argument("--cpu", action="store_true")
    ap.add_argument("--key", action="append", default=[], help="pose the head: shape key=value (e.g. rest_smile=1)")
    ap.add_argument("--scene", metavar="SHOT", help="compare in this performance's scene, from its camera (5:4:15x)")
    ap.add_argument("--orbit", type=float, default=None, help="with --scene: swing the camera this many degrees about the eyes (5:4:15z)")
    a = ap.parse_args(argv)
    keys = {k: float(v) for k, v in (x.split("=", 1) for x in a.key)} or None
    if a.scene:
        print(json.dumps(run_scene(a.cid, a.scene, a.head, a.cast, a.cpu, keys=keys, orbit=a.orbit), indent=2))
        return 0
    print(json.dumps(run(a.cid, a.head, a.cast, a.samples, a.cpu, keys=keys), indent=2))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
