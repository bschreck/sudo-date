"""Wrapped-head character candidate: a known-topology MPFB head fitted onto a generated head sculpt.

Implements 5:4:7k (and the ARKit rig and control sheet of 5:4:15g). The bpy work is in `blender_wrap.py`, run in its own process (MPFB loads only there).
No paid calls. The build's settings are the recipe variant `characters.<id>.candidates.<variant>` (5:4:7d):
its `src` beauty candidate and its `wrap` table over `variants.WRAP_DEFAULTS`; without a variant, the defaults.

  uv run python -m dma_studio.sprint.wrap build  --variant ada_wrap8 --name <new name> [--set key=json]
  uv run python -m dma_studio.sprint.wrap build  --src <assembled .blend> --name ada_wrap1   # defaults (+ --set, --smiling)
  uv run python -m dma_studio.sprint.wrap render --name ada_wrap1 [--samples 48]   # look-dev portrait + full
  uv run python -m dma_studio.sprint.wrap sheet  --name ada_wrap1 [--samples 48] [--only rest,blink,A] [--blend X]  # expression sheet
  uv run python -m dma_studio.sprint.wrap all    --src ... --name ...
  uv run python -m dma_studio.sprint.wrap sheet  --name ada_wrap9 --arkit --camera portrait   # ARKit control sheet (5:4:15g)

The candidate is saved self-contained as `.cache/candidates/<character>_wrap/<name>.blend` (never overwritten);
landmark debug output goes to `.cache/wrap/<name>/`.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
from pathlib import Path

STUDIO = Path(__file__).resolve().parents[3]
SCENE = "castle_library_cafe"
CID = "ada"
DEFAULT_SRC = STUDIO / ".cache" / "candidates" / "ada_B" / "B_parts3.blend"
SHEET_ORDER = ["rest", "neutral", "rest_smile", "blink", "brows_up", "smile", "A", "E", "O", "M", "F"]


def arkit_groups() -> list[tuple[str, dict[str, dict[str, float]]]]:
    """The ARKit control sheet (5:4:15g): rest, each ARKit key at 1 by group, a few combinations, and the 5:4:7k names
    as the rig's mixes of them (views)."""
    from ..variants import ARKIT_NAMES

    def pick(*pre):
        return {n: {n: 1.0} for n in ARKIT_NAMES if n.startswith(pre)}

    return [
        ("rest", {"rest": {}}),
        ("brows", pick("brow")),
        ("eyes", pick("eye")),
        ("cheeks / nose", pick("cheek", "nose")),
        ("jaw", pick("jaw") | {"jawOpen+mouthClose": {"jawOpen": 1.0, "mouthClose": 1.0}, "jawOpen.5+mouthClose.5": {"jawOpen": 0.5, "mouthClose": 0.5}}),
        ("mouth", pick("mouth")),
        ("tongue", {"tongueOut": {"tongueOut": 1.0}, "tongueOut+jawOpen.4": {"tongueOut": 1.0, "jawOpen": 0.4},
                    "tongueTipUp+jawOpen.4": {"tongueTipUp": 1.0, "jawOpen": 0.4}, "tongueUp+jawOpen.4": {"tongueUp": 1.0, "jawOpen": 0.4}}),
        ("speech range (small values, 5:4:15m)", {"jawOpen.2": {"jawOpen": 0.2}, "jawOpen.4": {"jawOpen": 0.4},
                                                  "jawOpen.4+mouthClose.4": {"jawOpen": 0.4, "mouthClose": 0.4},
                                                  "mouthRollUpper.5": {"mouthRollUpper": 0.5}, "browInnerUp.2": {"browInnerUp": 0.2},
                                                  "cheekSquint.2": {"cheekSquintLeft": 0.2, "cheekSquintRight": 0.2},
                                                  "eyeSquint.2": {"eyeSquintLeft": 0.2, "eyeSquintRight": 0.2},
                                                  "noseSneer.2": {"noseSneerLeft": 0.2, "noseSneerRight": 0.2}}),
        ("5:4:7k names as ARKit mixes", {k: {k: 1.0} for k in ("blink", "brows_up", "rest_smile", "smile")}
         | {k: {f"viseme_{k}": 1.0} for k in ("A", "E", "O", "M", "F")}),
    ]


def grouped_sheet(frames: dict[str, Path], groups: list[tuple[str, dict]], out: Path, title: str, cols: int = 8) -> Path:
    """A contact sheet with one titled block of rows per group."""
    from PIL import Image, ImageDraw

    from ..fidelity import _font

    cw, ch, lab, head = 270, 300, 30, 34
    rows = []  # (group title or None, [labels])
    for g, table in groups:
        ks = [k for k in table if k in frames]
        for i in range(0, len(ks), cols):
            rows.append((g if i == 0 else None, ks[i : i + cols]))
    hgt = 56 + sum((head if g else 0) + ch + lab for g, _ in rows) + 10
    sheet = Image.new("RGB", (cols * (cw + 8) + 10, hgt), (22, 22, 22))
    d = ImageDraw.Draw(sheet)
    d.text((10, 14), title, fill=(235, 235, 235), font=_font(20))
    y = 56
    for g, ks in rows:
        if g:
            d.text((10, y + 6), g, fill=(250, 210, 120), font=_font(22))
            y += head
        for i, k in enumerate(ks):
            x = 10 + i * (cw + 8)
            sheet.paste(Image.open(frames[k]).convert("RGB").resize((cw, ch), Image.LANCZOS), (x, y))
            d.text((x + 4, y + ch + 4), k, fill=(240, 240, 240), font=_font(17))
        y += ch + lab
    out.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out, quality=88, optimize=True)
    return out


def cand_path(cid: str, name: str) -> Path:
    return STUDIO / ".cache" / "candidates" / f"{cid}_wrap" / f"{name}.blend"


def debug_dir(name: str) -> Path:
    return STUDIO / ".cache" / "wrap" / name


def _run(mode: str, params: dict, tag: str) -> dict:
    d = Path(params["debug_dir"])
    d.mkdir(parents=True, exist_ok=True)
    pf = d / f"{mode}_params.json"
    pf.write_text(json.dumps(params, indent=2))
    r = subprocess.run([sys.executable, "-m", "dma_studio.sprint.blender_wrap", mode, str(pf)], cwd=STUDIO, capture_output=True, text=True)
    (d / f"{mode}.log").write_text(r.stdout[-20000:] + "\n--- stderr\n" + r.stderr[-20000:])
    line = next((ln for ln in r.stdout.splitlines() if ln.startswith(tag + " ")), None)
    if r.returncode or not line:
        sys.stderr.write(r.stdout[-3000:] + r.stderr[-3000:])
        raise SystemExit(f"wrap: {mode} failed (log in {d})")
    return json.loads(line[len(tag) + 1 :])


def settings_for(variant: str | None, overrides: dict | None = None, cid: str = CID) -> tuple[str | None, dict]:
    """(source candidate ref or None, full validated build settings): the recipe variant's (or the defaults)
    with `overrides` replacing whole top-level values; an unknown key is an error."""
    from .. import variants
    from ..recipe import load

    src, base = None, {}
    try:
        if variant:
            src, base = variants.wrap_variant(load(SCENE), cid, variant, build=True)
        return src, variants.WrapSettings.resolve({**base, **(overrides or {})}).settings()
    except (KeyError, variants.LegacyVariant) as e:
        raise SystemExit(f"wrap: {e.args[0]}") from e
    except ValueError as e:
        raise SystemExit(f"wrap: settings rejected by the recipe schema: {e}") from e


def build(src: Path, name: str, cid: str = CID, settings: dict | None = None) -> dict:
    """Build a wrapped head from full settings (settings_for); the default settings when none are given."""
    settings = settings if settings is not None else settings_for(None)[1]
    if cand_path(cid, name).exists():
        raise SystemExit(f"wrap: {cand_path(cid, name)} exists; candidates are never overwritten (pick a new name)")
    from .. import variants

    params = {"src": str(src), "out": str(cand_path(cid, name)), "debug_dir": str(debug_dir(name)), **settings}
    info = _run("build", params, "WRAP")
    variants.write_record(cand_path(cid, name), {"line": "wrap", "name": name, "src": str(src), "settings": settings})  # 5:4:7d drift check
    return info


def contact_sheet(frames: dict[str, Path], out: Path, title: str) -> Path:
    """Labelled grid of the expression close-ups."""
    from PIL import Image, ImageDraw

    from ..fidelity import _font

    order = SHEET_ORDER + [k for k in frames if k not in SHEET_ORDER]
    cells = [(k, Image.open(frames[k]).convert("RGB").resize((360, 400), Image.LANCZOS)) for k in order if k in frames]
    cols = 5
    rows = (len(cells) + cols - 1) // cols
    sheet = Image.new("RGB", (cols * 370 + 10, rows * 440 + 56), (22, 22, 22))
    d = ImageDraw.Draw(sheet)
    d.text((10, 14), title, fill=(235, 235, 235), font=_font(20))
    for i, (n, im) in enumerate(cells):
        x, y = 10 + (i % cols) * 370, 56 + (i // cols) * 440
        sheet.paste(im, (x, y))
        d.text((x + 6, y + 404), n, fill=(240, 240, 240), font=_font(24))
    out.parent.mkdir(parents=True, exist_ok=True)
    sheet.save(out, quality=88, optimize=True)
    return out


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="wrap", description="Wrap an MPFB head onto a generated head (Bible 5:4:7k)")
    ap.add_argument("mode", choices=["build", "render", "sheet", "all"])
    ap.add_argument("--variant", default=None, help="build: the recipe variant characters.<cid>.candidates.<variant> (its src and wrap settings)")
    ap.add_argument("--src", default=None, help=f"build: the sculpt's .blend (default: the variant's src, else {DEFAULT_SRC.name})")
    ap.add_argument("--name", default="ada_wrap1")
    ap.add_argument("--cid", default=CID)
    ap.add_argument("--samples", type=int, default=48)
    ap.add_argument("--sheet", default=None, help="contact sheet file name (default wrap_expressions<N>.jpg)")
    ap.add_argument("--only", default="", help="sheet: comma-separated subset of the keys (fast iteration)")
    ap.add_argument("--blend", default=None, help="sheet: render this .blend instead of the named candidate")
    ap.add_argument("--mix", action="append", default=[], help="sheet: an extra frame of raw key values: label=json")
    ap.add_argument("--yaw", type=float, default=12.0, help="sheet: camera yaw in degrees")
    ap.add_argument("--camera", choices=["close", "portrait"], default="close", help="sheet: `close` (85 mm from about 0.5 m, the sheets up to bram_wrap4) or `portrait` (the look-dev portrait's 85 mm from 1.75 m, the same face crop)")
    ap.add_argument("--arkit", action="store_true", help="sheet: the ARKit control sheet (rest, every ARKit key at 1, combinations, the 5:4:7k names as mixes), arkit_controls<N>.jpg (5:4:15g)")
    ap.add_argument("--cpu", action="store_true", help="sheet: render on the CPU (while another job holds the GPU's memory)")
    ap.add_argument("--smiling", action="store_true", help="the sculpt rests in a closed-mouth smile: add a neutral key, rest_smile at 0")
    ap.add_argument("--set", action="append", default=[], help="override one wrap setting (variants.WrapSettings): key=json")
    a = ap.parse_args(argv)
    blend = cand_path(a.cid, a.name)
    if a.mode in ("build", "all"):
        from .. import cache, variants
        from ..recipe import load

        over = {k: json.loads(v) for k, v in (s.split("=", 1) for s in a.set)}
        if a.smiling:
            over["source_smiles"] = True
        variant = a.variant
        if variant is None:  # an existing candidate's name builds its recipe variant
            ch = load(SCENE).characters.get(a.cid)
            if ch is not None and isinstance(ch.candidates.get(a.name), variants.WrapVariant):
                variant = a.name
        src_ref, settings = settings_for(variant, over, a.cid)
        src = Path(a.src) if a.src else cache.candidate_path(src_ref) if src_ref else DEFAULT_SRC
        info = build(src, a.name, a.cid, settings)
        print(json.dumps({k: v for k, v in info.items() if k not in ("shape_keys",)}, indent=2))
    if a.mode in ("render", "all"):
        from .. import fidelity
        from ..recipe import load

        recipe = load(SCENE)
        src_name = Path(a.src).stem if a.src else settings_for(a.variant, cid=a.cid)[0].split("/")[-1] if a.variant else DEFAULT_SRC.stem
        print(fidelity.render_candidate(recipe, a.cid, a.name, blend, samples=a.samples, note=f"MPFB head wrapped onto {src_name}'s sculpt, baked colour/normal, rest_smile key (5:4:7k)"))
    if a.mode in ("sheet", "all"):
        from .. import fidelity
        from ..recipe import load

        recipe = load(SCENE)
        root = fidelity.lookdev_dir(recipe, a.cid)
        # scratch builds (not `<cid>_wrap<N>`) keep their frames and sheet in the debug dir, out of the scene tree
        scratch = not a.name.startswith(f"{a.cid}_wrap")
        frames_dir = (debug_dir(a.name) / "expressions") if scratch else (root / a.name / "expressions")
        sp = {"blend": str(a.blend or blend), "height": recipe.characters[a.cid].height, "samples": a.samples, "out_dir": str(frames_dir),
              "debug_dir": str(debug_dir(a.name)), "yaw": a.yaw, "camera": a.camera}
        if a.mix:
            sp["mixes"] = {k: json.loads(v) for k, v in (m.split("=", 1) for m in a.mix)}
        if a.cpu:
            sp["cpu"] = True
        if a.only:
            sp["only"] = [k.strip() for k in a.only.split(",") if k.strip()]
        groups = arkit_groups() if a.arkit else None
        if groups:
            sp["table"] = {k: v for _, t in groups for k, v in t.items()}
            sp["out_dir"] = str(Path(sp["out_dir"]).parent / "arkit")
        res = _run("sheet", sp, "SHEET")
        digits = "".join(ch for ch in a.name.split("wrap")[-1] if ch.isdigit()) or "1"
        if groups:
            sheet = (debug_dir(a.name) if scratch else root) / (a.sheet or f"arkit_controls{digits}.jpg")
            print(grouped_sheet({k: Path(v) for k, v in res.items()}, groups, sheet,
                                f"{a.name}: the standard ARKit controls on the wrapped head, each at 1 (5:4:15g)"))
            return 0
        sheet = (debug_dir(a.name) if scratch else root) / (a.sheet or f"wrap_expressions{digits}.jpg")
        print(contact_sheet({k: Path(v) for k, v in res.items()}, sheet, f"{a.name}: MPFB head wrapped onto the generated sculpt, native face keys (5:4:7k)"))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
