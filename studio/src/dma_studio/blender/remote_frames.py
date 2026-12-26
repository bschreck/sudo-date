"""Render a prepared playblast's frames on a render host (Implements 5:4:17k).

Standalone: it imports bpy and the standard library only, so it runs with any Python that has the bpy module
(a render host's venv), without the studio package. `python remote_frames.py job.json`, where the job names
`blend` (the prepared scene, its external files beside it at their relative places), `frames` (the output
folder), `first` and `last` (inclusive frame range) and `locks` (files to hold, one at a time per machine:
the host's own render lock, and any studio checkout's `gpu.lock` already there, so a render here never runs
beside another Cycles render on the same GPU). Writes `f%04d.png` and `seconds.txt` (seconds per frame).
"""

import contextlib
import fcntl
import json
import os
import sys
import time
from pathlib import Path


@contextlib.contextmanager
def held(paths):
    files = []
    try:
        for p in paths:
            p = Path(os.path.expanduser(p))
            if p.name != "render.lock" and not p.exists():
                continue  # another checkout's lock is held only if it is there; never created
            p.parent.mkdir(parents=True, exist_ok=True)
            f = p.open("a")
            t0 = time.time()
            fcntl.flock(f, fcntl.LOCK_EX)
            if time.time() - t0 > 1:
                print(f"remote_frames: waited {time.time() - t0:.0f} s for {p}", flush=True)
            files.append(f)
        yield
    finally:
        for f in reversed(files):
            fcntl.flock(f, fcntl.LOCK_UN)
            f.close()


def gpu(cy, settings=None):
    import bpy

    prefs = bpy.context.preferences.addons["cycles"].preferences
    for k, v in (settings or {}).items():  # Cycles device preferences, e.g. metalrt
        setattr(prefs, k, v)
    for kind in ("METAL", "OPTIX", "CUDA", "HIP", "ONEAPI"):
        try:
            prefs.compute_device_type = kind
        except TypeError:
            continue
        prefs.get_devices()
        if any(d.type == kind for d in prefs.devices):
            for d in prefs.devices:
                d.use = d.type == kind
            cy.device = "GPU"
            return kind
    cy.device = "CPU"
    return "CPU"


def main(job_path):
    import bpy

    job = json.loads(Path(job_path).read_text())
    out = Path(job["frames"]).expanduser().resolve()  # relative paths are under the scratch folder (the cwd)
    out.mkdir(parents=True, exist_ok=True)
    with held(job.get("locks", [])):
        bpy.ops.wm.open_mainfile(filepath=str(Path(job["blend"]).expanduser().resolve()))
        sc = bpy.context.scene
        missing = [im.filepath for im in bpy.data.images
                   if im.source == "FILE" and im.packed_file is None and im.filepath
                   and not Path(bpy.path.abspath(im.filepath)).exists()]
        if missing:
            raise SystemExit(f"remote_frames: {len(missing)} images missing beside the blend, e.g. {missing[:3]}")
        dev = gpu(sc.cycles, job.get("cycles_prefs")) if sc.render.engine == "CYCLES" else "-"
        print(f"remote_frames: {sc.render.engine} on {dev}, frames {job['first']}-{job['last']}", flush=True)
        t0 = time.perf_counter()
        for f in range(job["first"], job["last"] + 1):
            sc.frame_set(f)
            sc.render.filepath = str(out / f"f{f:04d}.png")
            bpy.ops.render.render(write_still=True)
            print(f"remote_frames: f{f:04d} {time.perf_counter() - t0:.1f} s", flush=True)
        spf = (time.perf_counter() - t0) / (job["last"] - job["first"] + 1)
    (out / "seconds.txt").write_text(f"{spf:.2f}\n")
    print(f"remote_frames: {spf:.2f} s/frame", flush=True)


if __name__ == "__main__":
    main(sys.argv[1])
