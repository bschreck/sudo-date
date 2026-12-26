"""The `studio` CLI.

Implements 5:4:1a, 5:4:2b, 5:4:4a, 5:4:7d (candidate copy, set guard, drift check), 5:4:8a, 5:4:10a, 5:4:15e, 5:4:15k, 5:4:15o, 5:4:17k, 5:4:19e.
"""

from __future__ import annotations

import argparse
from pathlib import Path
import sys

from . import cache, recipe


def main(argv: list[str] | None = None) -> int:
    args = sys.argv[1:] if argv is None else list(argv)
    if args[:2] == ["character", "copy"]:
        return _copy(args[2:])
    ap = argparse.ArgumentParser(prog="studio", description="sudo.date scene studio (Bible 5:4)")
    sub = ap.add_subparsers(dest="cmd", required=True)

    p = sub.add_parser("set", help="change one recipe value (5:4:2b)")
    p.add_argument("scene")
    p.add_argument("path")
    p.add_argument("value")
    p.add_argument("--force-built", action="store_true", help="edit a value of a candidate whose file is already built (5:4:7d)")

    p = sub.add_parser("check", help="validate the recipe and refresh scene.lock (5:4:2a, 5:4:3a)")
    p.add_argument("scene")

    p = sub.add_parser("look", help="generate target-look option sheets (5:4:4a)")
    p.add_argument("scene")
    p.add_argument("--group", choices=["environment", "characters", "all"], default="all")
    p.add_argument("--round", dest="rnd", help="look round id (default: the last one in the recipe)")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--approve-over-cap", action="store_true")

    p = sub.add_parser("character", help="character sheets, then rigged meshes (5:4:7a); "
                       "`studio character copy <scene> <char> <from> <to>` copies a candidate variant (5:4:7d)")
    p.add_argument("scene")
    p.add_argument("step", choices=["sheet", "isolate", "front", "mesh", "lookdev", "compare"])
    p.add_argument("--only", action="append", help="limit to these character ids")
    p.add_argument("--candidate", action="append", help="for lookdev: NAME=PATH of a GLB or .blend (repeatable); default: the pinned mesh as 'baseline'")
    p.add_argument("--turn", type=float, default=0.0, help="for lookdev: degrees to turn the candidate so it faces the camera")
    p.add_argument("--samples", type=int, default=96)
    p.add_argument("--shade", choices=["none", "auto", "eyes", "skin"], default="none", help="for lookdev: apply the charshade kit (real eyes and/or skin, hair and cloth shading)")
    p.add_argument("--shade-settings", help="for lookdev: the kit's settings as inline JSON or a JSON file (charshade.SETTINGS_DEFAULTS); implies its mode")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--approve-over-cap", action="store_true")

    p = sub.add_parser("props", help="isolated prop concepts, then image-to-3D meshes (5:4:5a)")
    p.add_argument("scene")
    p.add_argument("step", choices=["concept", "mesh", "paintings", "backdrop", "estimate", "compare"])
    p.add_argument("--tier", action="append", help="for compare: mesh tiers to try (repeatable)")
    p.add_argument("--only", action="append", help="limit to these prop ids")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--approve-over-cap", action="store_true")

    p = sub.add_parser("cache", help="mirror the paid cache stages to GCS (5:4:3a)")
    p.add_argument("action", choices=["push", "pull", "size"])
    p.add_argument("--dry-run", action="store_true")

    p = sub.add_parser("open", help="build scene.blend for hand editing (5:4:9a)")
    p.add_argument("scene")
    p.add_argument("--force", action="store_true", help="overwrite unpulled hand edits")

    p = sub.add_parser("pull", help="read hand edits in scene.blend back into scene.toml (5:4:9a)")
    p.add_argument("scene")
    p.add_argument("--dry-run", action="store_true")

    p = sub.add_parser("diff", help="compare two takes' recipes (5:4:8a)")
    p.add_argument("scene")
    p.add_argument("a", help="take number, or 'current'")
    p.add_argument("b", help="take number, or 'current'")

    p = sub.add_parser("restore", help="roll the recipe back to a take (5:4:8a)")
    p.add_argument("scene")
    p.add_argument("take")
    p.add_argument("--only", choices=LAYERS, help="restore just this layer")

    p = sub.add_parser("regen", help="unpin and regenerate one element (5:4:3b)")
    p.add_argument("scene")
    p.add_argument("path", help="e.g. look.r3.environment.menu_text or props.mug_a")
    p.add_argument("--from", dest="from_stage", choices=["concept", "mesh"], default="concept")
    p.add_argument("--dry-run", action="store_true")
    p.add_argument("--approve-over-cap", action="store_true")

    p = sub.add_parser("render", help="render a numbered take (5:4:8a)")
    p.add_argument("scene")
    p.add_argument("--quality", choices=["preview", "final"], default="preview")
    p.add_argument("--camera", action="append", help="limit to these cameras")
    p.add_argument("--samples", type=int, help="override render.final_samples / preview_samples")
    p.add_argument("--dry-run", action="store_true")

    p = sub.add_parser("perform", help="bake a performance, check it, and render its playblast (5:4:14a)")
    p.add_argument("scene")
    p.add_argument("shot", help="performances/<shot>.toml")
    p.add_argument("--quality", choices=["preview", "final"], default="preview")
    p.add_argument("--render-host", help="a providers.toml [render_hosts] name to render the playblast frames on (5:4:17k)")
    p.add_argument("--dry-run", action="store_true")

    p = sub.add_parser("calibrate-face", help="fit a character head's per-control face gains to the speech model's face (5:4:15k)")
    p.add_argument("scene")
    p.add_argument("shot", help="performances/<shot>.toml: casts the head and names the curves")
    p.add_argument("--character", required=True)
    p.add_argument("--write", action="store_true", help="write the gains into the performance's face.gains")

    p = sub.add_parser("speech", help="dialogue wav -> ARKit face curves with Audio2Face-3D on the CPU (5:4:15e)")
    from .perform import speech

    speech.add_arguments(p)

    p = sub.add_parser("voice", help="a line of dialogue -> wav with Chatterbox TTS, or --measure a take (5:4:19c)")
    from .perform import voice

    voice.add_arguments(p)

    p = sub.add_parser("capture-face", help="video of a person speaking -> ARKit face curves with MediaPipe (5:4:15o)")
    from .perform import capture

    capture.add_arguments(p)

    a = ap.parse_args(argv)
    try:
        return _dispatch(a)
    except (recipe.RecipeError, RuntimeError) as e:
        print(f"studio: {e}", file=sys.stderr)
        return 2


def _copy(argv: list[str]) -> int:
    """`studio character copy <scene> <char> <from> <to>`: start a new candidate from a variant (5:4:7d)."""
    from . import variants

    ap = argparse.ArgumentParser(prog="studio character copy", description="copy characters.<char>.candidates.<from> as <to> (5:4:7d)")
    ap.add_argument("scene")
    ap.add_argument("char")
    ap.add_argument("src", metavar="from")
    ap.add_argument("dst", metavar="to")
    a = ap.parse_args(argv)
    try:
        p = recipe.recipe_path(a.scene)
        p.write_text(variants.copy_text(p.read_text(), a.char, a.src, a.dst))
        cache.write_lock(a.scene, cache.scene_keys(recipe.load(a.scene)))
    except recipe.RecipeError as e:
        print(f"studio: {e}", file=sys.stderr)
        return 2
    print(f"characters.{a.char}.candidates.{a.dst}: copied from {a.src}")
    return 0


def _json_arg(v: str | None):
    """Inline JSON, or the path of a JSON file."""
    if v is None:
        return None
    import json

    p = Path(v)
    return json.loads(p.read_text() if not v.lstrip().startswith("{") and p.exists() else v)


def _dispatch(a: argparse.Namespace) -> int:
    if a.cmd == "cache":
        from . import mirror

        if a.action == "size":
            print(f"mirrored stages: {mirror.local_size() / 1e9:.2f} GB")
        else:
            getattr(mirror, a.action)(a.dry_run)
        return 0
    if a.cmd == "speech":
        from .perform import speech

        return speech.run_cli(a)
    if a.cmd == "voice":
        from .perform import voice

        return voice.run_cli(a)
    if a.cmd == "capture-face":
        from .perform import capture

        return capture.run_cli(a)
    if a.cmd == "diff":
        return _diff(a)
    if a.cmd == "restore":
        return _restore(a)
    if a.cmd == "set":
        from . import variants

        why = None if a.force_built else variants.set_guard(recipe.load(a.scene), a.path)
        if why:
            raise recipe.RecipeError(why)
        before, after = recipe.set_in_scene(a.scene, a.path, a.value)
        cache.write_lock(a.scene, cache.scene_keys(recipe.load(a.scene)))
        print(f"{a.path}: {before!r} -> {after!r}")
        return 0
    r = recipe.load(a.scene)
    if a.cmd == "check":
        cache.write_lock(a.scene, cache.scene_keys(r))
        print(f"{a.scene}: recipe valid, scene.lock written")
        from . import variants

        for level, msg in variants.drift(r):  # never fatal (5:4:7d)
            print(f"studio: {level}: {msg}", file=sys.stderr if level == "warning" else sys.stdout)
        return 0
    if a.cmd == "look":
        from . import look

        groups = ["environment", "characters"] if a.group == "all" else [a.group]
        rnd = a.rnd or list(r.look.rounds)[-1]
        for out in look.run(r, rnd, groups, a.dry_run, a.approve_over_cap):
            print(f"contact sheet: {out}")
        return 0
    if a.cmd == "character":
        from . import characters

        if a.step == "sheet":
            out = characters.run_sheets(r, a.only, a.dry_run, a.approve_over_cap)
            if out:
                print(f"contact sheet: {out}")
        elif a.step == "isolate":
            characters.run_isolate(r, a.only, a.dry_run, a.approve_over_cap)
        elif a.step == "front":
            out = characters.run_fronts(r, a.only, a.dry_run, a.approve_over_cap)
            if out:
                print(f"contact sheet: {out}")
        elif a.step in ("lookdev", "compare"):
            from . import fidelity

            for cid in a.only or list(r.characters):
                if a.step == "compare":
                    print(f"comparison sheet: {fidelity.compare(r, cid)}")
                    continue
                cands = [c.split("=", 1) for c in a.candidate or []]
                if not cands:
                    glb = characters.rigged_glb(r, cid)
                    if glb is None:
                        raise SystemExit(f"characters.{cid}: no pinned mesh; pass --candidate NAME=PATH")
                    cands = [("baseline", str(glb))]
                for name, path in cands:
                    print(fidelity.render_candidate(r, cid, name, Path(path), a.turn, a.samples, shade=a.shade, shade_settings=_json_arg(a.shade_settings)))
        else:
            characters.run_meshes(r, a.only, a.dry_run, a.approve_over_cap)
        return 0
    if a.cmd == "props":
        from . import props

        if a.step == "concept":
            out = props.run_concepts(r, a.only, a.dry_run, a.approve_over_cap)
            if out:
                print(f"contact sheet: {out}")
        elif a.step == "mesh":
            props.run_meshes(r, a.only, a.dry_run, a.approve_over_cap)
        elif a.step == "backdrop":
            props.run_backdrop(r, a.dry_run, a.approve_over_cap)
        elif a.step == "compare":
            if not a.only or not a.tier:
                print("studio: compare needs --only <prop> and --tier <tier>", file=sys.stderr)
                return 2
            props.compare_tiers(r, a.only, a.tier, a.dry_run, a.approve_over_cap)
        elif a.step == "paintings":
            out = props.run_paintings(r, a.dry_run, a.approve_over_cap)
            if out:
                print(f"contact sheet: {out}")
        else:
            props.run_concepts(r, a.only, True, True)
            props.run_meshes(r, a.only, True, True)
            print(f"total for this batch: {props.estimate(r, a.only):.2f} USD")
        return 0
    if a.cmd == "regen":
        return _regen(r, a)
    if a.cmd == "open":
        return _open(r, a)
    if a.cmd == "pull":
        return _pull(r, a)
    if a.cmd == "render":
        from . import takes

        takes.run(r, a.quality, a.camera, a.dry_run, a.samples)
        return 0
    if a.cmd == "calibrate-face":
        from . import performance

        performance.calibrate_face(r, a.shot, a.character, a.write)
        return 0
    if a.cmd == "perform":
        from . import performance

        performance.run(r, a.shot, a.quality, a.dry_run, a.render_host)
        return 0
    return 1


LAYERS = ["style", "look", "environment", "props", "lighting", "characters", "cameras", "render", "budget"]


def _take_text(scene: str, which: str) -> str:
    if which == "current":
        return recipe.recipe_path(scene).read_text()
    p = recipe.scene_dir(scene) / "takes" / f"{int(which):04d}" / "recipe.toml"
    if not p.exists():
        raise RuntimeError(f"no take {which}")
    return p.read_text()


def flat(obj, prefix=""):
    if isinstance(obj, dict):
        out = {}
        for k, v in obj.items():
            out.update(flat(v, f"{prefix}{k}."))
        return out
    return {prefix.rstrip("."): obj}


def _diff(a: argparse.Namespace) -> int:
    fa = flat(recipe.load_text(_take_text(a.scene, a.a)).model_dump(mode="json"))
    fb = flat(recipe.load_text(_take_text(a.scene, a.b)).model_dump(mode="json"))
    keys = sorted(k for k in fa.keys() | fb.keys() if fa.get(k) != fb.get(k))
    for k in keys:
        print(f"{k}: {fa.get(k)!r} -> {fb.get(k)!r}")
    if not keys:
        print("no differences")
    return 0


def _restore(a: argparse.Namespace) -> int:
    import tomlkit

    take = tomlkit.parse(_take_text(a.scene, a.take))
    path = recipe.recipe_path(a.scene)
    if a.only:
        cur = tomlkit.parse(path.read_text())
        cur[a.only] = take[a.only]
        text = tomlkit.dumps(cur)
    else:
        text = tomlkit.dumps(take)
    recipe.load_text(text)  # validate
    path.write_text(text)
    cache.write_lock(a.scene, cache.scene_keys(recipe.load_text(text)))
    print(f"restored {a.only or 'recipe'} from take {a.take}")
    return 0


def _blend(scene: str):
    return recipe.scene_dir(scene) / "scene.blend"


def _open(r: recipe.Recipe, a: argparse.Namespace) -> int:
    from . import takes
    from .blender import handedit

    out = _blend(a.scene)
    if out.exists() and not a.force:
        edits = handedit.read_edits(r, out)
        if edits:
            raise RuntimeError(f"{out} has {len(edits)} unpulled hand edits; run `studio pull` first or pass --force")
    lit, _ = takes.ensure_lit(r)
    handedit.open_scene(r, lit, out)
    print(f"opened {out} (edit in Blender, save, then `studio pull {a.scene}`)")
    return 0


def _pull(r: recipe.Recipe, a: argparse.Namespace) -> int:
    from .blender import handedit

    edits = handedit.read_edits(r, _blend(a.scene))
    if not edits:
        print("no hand edits")
        return 0
    path = recipe.recipe_path(a.scene)
    text = path.read_text()
    for k, v in sorted(edits.items()):
        text = recipe.set_value(text, k, v)
        print(f"  {k} = {v!r}")
    if not a.dry_run:
        path.write_text(text)
        cache.write_lock(a.scene, cache.scene_keys(recipe.load_text(text)))
    return 0


def _regen(r: recipe.Recipe, a: argparse.Namespace) -> int:
    parts = a.path.split(".")
    if parts[0] == "look" and len(parts) == 4:
        from . import look

        lock = cache.read_lock(a.scene)
        if a.path not in lock:
            raise RuntimeError(f"{a.path} is not pinned; nothing to regenerate")
        if not a.dry_run:
            cache.write_lock(a.scene, {}, unpin=(a.path,))
        groups = [parts[2]]
        for out in look.run(r, parts[1], groups, a.dry_run, a.approve_over_cap):
            print(f"contact sheet: {out}")
        return 0
    if parts[0] == "props" and len(parts) == 2:
        from . import props

        lock = cache.read_lock(a.scene)
        ck = lock.get(a.path, {}).get("concept")
        if not ck:
            raise RuntimeError(f"{a.path} has no pinned concept; nothing to regenerate")
        # Props sharing this concept are instances of one piece; they regenerate together.
        shared = sorted(k for k, v in lock.items() if k.startswith("props.") and v.get("concept") == ck)
        print(f"regenerating {a.path} (shared by {', '.join(s.split('.', 1)[1] for s in shared)})")
        if not a.dry_run:
            cache.write_lock(a.scene, {}, unpin=tuple(shared))
        out = props.run_concepts(r, [s.split(".", 1)[1] for s in shared], a.dry_run, a.approve_over_cap)
        if out:
            print(f"contact sheet: {out}")
        return 0
    raise RuntimeError("regen supports look.<round>.<group>.<option> and props.<id> paths")


if __name__ == "__main__":
    raise SystemExit(main())
