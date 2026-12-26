"""Render a performance's playblast frames on another machine (Implements 5:4:17k).

The bake stays here. The playblast's scene, set up as a local render would be, is saved beside the playblast
stage with every external file it reads mirrored at the same place under a scratch folder on the host
(`<root>/<playblast key>/`, by rsync over ssh); the host renders the frames with its own Python that has bpy
and the standalone `blender/remote_frames.py`, under a render lock; the frames come back into the local
playblast stage and the scratch folder is removed. The playblast key does not name the host. Hosts are
`providers.toml` `[render_hosts.<name>]`: `ssh` (the ssh destination, default the name), `python` (a Python
with bpy on the host), `root` (the scratch folder, under the host's home), `locks` (extra lock files held if
they exist there, e.g. another checkout's `gpu.lock`). Any failure before the frames are back returns None so
the caller renders here, saying why.
"""

from __future__ import annotations

import json
import shlex
import subprocess
import time
from pathlib import Path

import tomlkit

from .recipe import STUDIO_ROOT

CONFIG = STUDIO_ROOT / "providers.toml"
SCRIPT = Path(__file__).parent / "blender" / "remote_frames.py"


class HostError(RuntimeError):
    pass


def host_config(name: str, config: Path = CONFIG) -> dict:
    hosts = tomlkit.parse(config.read_text()).unwrap().get("render_hosts", {})
    if name not in hosts:
        raise HostError(f"providers.toml has no [render_hosts.{name}]")
    h = hosts[name]
    if "python" not in h:
        raise HostError(f"[render_hosts.{name}] names no python")
    root = h.get("root", "dma_render")
    root = root[2:] if root.startswith("~/") else root
    return {"name": name, "ssh": h.get("ssh", name), "python": h["python"], "root": root.rstrip("/"),
            "locks": list(h.get("locks", [])), "cycles_prefs": dict(h.get("cycles_prefs", {})), "timeout_s": int(h.get("connect_timeout_s", 8))}


def _ssh(h: dict) -> list[str]:
    return ["ssh", "-o", "BatchMode=yes", "-o", f"ConnectTimeout={h['timeout_s']}", h["ssh"]]


def _remote_path(p: str) -> str:
    """A shell word for a path under the host's home (`~` expands; the rest is quoted)."""
    return shlex.quote(p) if p.startswith("/") else "~/" + shlex.quote(p)


def check(h: dict) -> None:
    """Raise HostError unless the host answers over ssh and its Python imports bpy."""
    py = h["python"]
    py = py if py.startswith("/") else "~/" + py.removeprefix("~/")
    cmd = _ssh(h) + [f"test -x {py} && {py} -c 'import bpy; print(bpy.app.version_string)'"]
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=h["timeout_s"] + 60)
    except subprocess.TimeoutExpired:
        raise HostError(f"{h['ssh']}: no answer within {h['timeout_s'] + 60} s") from None
    if r.returncode == 255:
        raise HostError(f"{h['ssh']}: ssh failed ({(r.stderr.strip().splitlines() or ['unreachable'])[-1]})")
    if r.returncode != 0:
        raise HostError(f"{h['ssh']}: {py} cannot import bpy ({(r.stderr.strip().splitlines() or ['missing'])[-1]})")
    h["blender"] = r.stdout.strip().splitlines()[-1] if r.stdout.strip() else "?"


def shipment(blend: Path, deps: list[Path], base: Path = STUDIO_ROOT) -> list[str]:
    """The files to mirror, relative to `base` (the blend's relative paths resolve the same under the
    scratch folder); raises HostError for a file outside `base` or missing here."""
    rel = []
    for p in [blend, *deps]:
        p = Path(p).resolve()
        try:
            r = p.relative_to(base.resolve())
        except ValueError:
            raise HostError(f"{p} is outside {base}; it would not resolve on the host") from None
        if not p.exists():
            raise HostError(f"{p} is missing here")
        rel.append(str(r))
    return sorted(set(rel))


def render(h: dict, key: str, blend: Path, deps: list[Path], frames_dir: Path, first: int, last: int,
           base: Path = STUDIO_ROOT) -> float:
    """Ship, render on the host under its lock, pull the frames into `frames_dir`; returns the host's seconds
    per frame. The scratch folder is removed whether or not the render succeeds."""
    files = shipment(blend, deps, base)
    scratch = f"{h['root']}/{key}"
    rq = _remote_path(scratch)
    lst = frames_dir.parent / "remote_files.txt"
    lst.write_text("\n".join(files) + "\n")
    job = {"blend": str(Path(blend).resolve().relative_to(base.resolve())), "frames": "frames", "first": first,
           "last": last, "locks": [f"~/{h['root']}/render.lock", *h["locks"]], "cycles_prefs": h["cycles_prefs"]}
    (frames_dir.parent / "remote_job.json").write_text(json.dumps(job, indent=1))
    rsh = " ".join(shlex.quote(a) for a in _ssh(h)[:-1])
    t0 = time.perf_counter()
    try:
        subprocess.run(_ssh(h) + [f"mkdir -p {rq}"], check=True)
        size = sum((base / f).stat().st_size for f in files) / 1e6
        print(f"playblast: shipping {len(files)} files ({size:.0f} MB) to {h['ssh']}:~/{scratch}")
        subprocess.run(["rsync", "-a", "--files-from", str(lst), "-e", rsh, f"{base}/", f"{h['ssh']}:{scratch}/"], check=True)
        subprocess.run(["rsync", "-a", "-e", rsh, str(SCRIPT), str(frames_dir.parent / "remote_job.json"),
                        f"{h['ssh']}:{scratch}/"], check=True)
        t1 = time.perf_counter()
        py = h["python"] if h["python"].startswith("/") else "~/" + h["python"].removeprefix("~/")
        subprocess.run(_ssh(h) + [f"cd {rq} && {py} remote_frames.py remote_job.json"], check=True)
        frames_dir.mkdir(parents=True, exist_ok=True)
        subprocess.run(["rsync", "-a", "-e", rsh, f"{h['ssh']}:{scratch}/frames/", f"{frames_dir}/"], check=True)
    except subprocess.CalledProcessError as e:
        raise HostError(f"{h['ssh']}: {' '.join(e.cmd[:2]) if isinstance(e.cmd, list) else e.cmd} exited {e.returncode}") from None
    finally:
        subprocess.run(_ssh(h) + [f"rm -rf {rq}"], check=False)
    got = sorted(frames_dir.glob("f*.png"))
    if len(got) != last - first + 1:
        raise HostError(f"{h['ssh']}: {len(got)} frames came back, expected {last - first + 1}")
    spf = float((frames_dir / "seconds.txt").read_text())
    (frames_dir / "seconds.txt").unlink()
    print(f"playblast: {len(got)} frames on {h['ssh']} at {spf:.1f} s/frame; "
          f"ship {t1 - t0:.0f} s, all in {time.perf_counter() - t0:.0f} s")
    return spf
