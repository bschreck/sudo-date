"""Authored-human character candidate (fidelity sprint C): MPFB base human, stylised in bpy.

Implements 5:4:7g (renders through 5:4:7d). The bpy work lives in `blender_built.py` and
runs in its own Python process so MPFB (GPLv3 build tool, vendored under
`studio/.cache/vendor/mpfb2`) never loads into other studio processes; the saved `.blend`
needs nothing from MPFB. No paid calls.

Run: `uv run python -m dma_studio.sprint.built [build|render|all] [--samples 64] [--set key=json]`.
"""

from __future__ import annotations

import argparse
import json
import subprocess
import sys
import time
from pathlib import Path

from ..recipe import Recipe, load as load_recipe

SCENE = "castle_library_cafe"
CID = "ada"
NAME = "C_mpfb"  # versions render as C_mpfb2, C_mpfb3, ... (render machines commit by name)
STUDIO = Path(__file__).resolve().parents[3]
CAND_DIR = STUDIO / ".cache" / "candidates" / "ada_C"
OUT = CAND_DIR / "ada.blend"
MPFB_SRC = STUDIO / ".cache" / "vendor" / "mpfb2" / "src" / "mpfb"


def params_for(recipe: Recipe, cid: str, overrides: dict | None = None) -> dict:
    """Recipe values that steer the build; everything else uses the defaults in blender_built."""
    ch = recipe.characters[cid]
    pal = list(getattr(ch, "palette", []) or [])
    p: dict = {"out": str(OUT), "seed": int(getattr(ch, "seed", 71) or 71)}
    if len(pal) >= 3:
        p.update(palette_skin=pal[0], palette_coat=pal[1], palette_hair_color=pal[2])
    eye = float(getattr(ch, "eye_scale", 1.0) or 1.0)
    p["eye_scale"] = eye  # multiplies the stylised eye-socket scale
    return {**p, **(overrides or {})}


def build(recipe: Recipe, cid: str = CID, overrides: dict | None = None) -> dict:
    if not MPFB_SRC.exists():
        raise SystemExit(f"MPFB source missing at {MPFB_SRC} (see Bible 5:4:7d)")
    params = params_for(recipe, cid, overrides)
    Path(params["out"]).parent.mkdir(parents=True, exist_ok=True)
    pf = Path(params["out"]).parent / "params.json"
    pf.write_text(json.dumps(params, indent=2))
    t0 = time.perf_counter()
    r = subprocess.run([sys.executable, "-m", "dma_studio.sprint.blender_built", str(pf)], cwd=STUDIO, capture_output=True, text=True)
    if r.returncode != 0:
        sys.stderr.write(r.stdout[-4000:] + r.stderr[-4000:])
        raise SystemExit("built: blender build failed")
    line = next((ln for ln in r.stdout.splitlines() if ln.startswith("BUILT ")), "BUILT {}")
    info = json.loads(line[6:])
    info["build_s"] = round(time.perf_counter() - t0, 1)
    return info


def versioned(version: int) -> tuple[str, Path]:
    """Candidate name and a frozen copy of the current build for that version."""
    import shutil

    name = NAME if version <= 1 else f"{NAME}{version}"
    dst = CAND_DIR / f"ada_v{version}.blend"
    shutil.copyfile(OUT, dst)
    return name, dst


def render(recipe: Recipe, cid: str = CID, samples: int = 64, version: int = 1) -> dict:
    from .. import fidelity

    name, src = versioned(version)
    return fidelity.render_candidate(recipe, cid, name, src, samples=samples, note="MPFB 2.0.18 base human, procedural stylisation, eyes, hair curves and shell garments (5:4:7g)")


def main(argv: list[str] | None = None) -> int:
    ap = argparse.ArgumentParser(prog="built", description="fidelity sprint candidate C (Bible 5:4:7g)")
    ap.add_argument("step", nargs="?", default="all", choices=["build", "render", "all"])
    ap.add_argument("--samples", type=int, default=64)
    ap.add_argument("--version", type=int, default=1, help="candidate version: renders as C_mpfb<version> from ada_v<version>.blend")
    ap.add_argument("--set", action="append", default=[], help="override a build parameter: key=json")
    a = ap.parse_args(argv)
    recipe = load_recipe(SCENE)
    over = {k: json.loads(v) for k, v in (s.split("=", 1) for s in a.set)}
    if a.step in ("build", "all"):
        print(json.dumps(build(recipe, CID, over), indent=2))
    if a.step in ("render", "all"):
        print(render(recipe, CID, a.samples, a.version))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
