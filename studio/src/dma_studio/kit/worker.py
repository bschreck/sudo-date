"""Implements 13:3:1c, 13:3:1d, 13:14:3j, 13:14:3l — the kit worker: claims character jobs from the service, builds
their kits, and uploads them (or reports why not), fenced to its claim's attempt; then bakes the kit's film atlases
and publishes them to the bucket (`DMA_GCS_BUCKET`), which never fails the kit.

Run: DMA_SERVER_URL=... DMA_WORKER_TOKEN=... python -m dma_studio.kit.worker --work WORK [--root DIR] [--once]
"""

from __future__ import annotations

import os
import sys
import time
import traceback
from pathlib import Path

import httpx

from . import build as B
from . import measure as M

POLL_SECONDS = 30
MAX_BACKOFF_SECONDS = 600


class Server:
    def __init__(self, url: str, token: str):
        self.url = url.rstrip("/")
        self.s = httpx.Client(headers={"Authorization": f"Bearer {token}"}, timeout=600)

    def claim(self) -> dict | None:
        r = self.s.post(f"{self.url}/api/v1/worker/kits/claim")
        if r.status_code == 204:
            return None
        r.raise_for_status()
        return r.json()

    def fetch(self, job: dict, what: str, dest: Path) -> Path:
        r = self.s.get(f"{self.url}/api/v1/worker/kits/{job['job_id']}/{what}")
        r.raise_for_status()
        dest.write_bytes(r.content)
        return dest

    def upload(self, job: dict, z: Path) -> None:
        r = self.s.put(f"{self.url}/api/v1/worker/kits/{job['job_id']}/kit", params={"attempt": job["attempt"]},
                       content=z.read_bytes(), headers={"Content-Type": "application/zip"})
        r.raise_for_status()

    def fail(self, job: dict, error: str, rejected: bool) -> None:
        try:
            self.s.post(f"{self.url}/api/v1/worker/kits/{job['job_id']}/fail", params={"attempt": job["attempt"]},
                        json={"error": error[:500], "rejected": rejected})
        except httpx.HTTPError as e:
            print(f"  could not report the failure: {e}", flush=True)


def run_job(srv: Server, job: dict, work: Path, root: Path) -> Path:
    out = root / f"kit_{job['job_id']}"
    out.mkdir(parents=True, exist_ok=True)
    design = srv.fetch(job, "design", out / "upload_design") if job.get("has_design") else None
    reference = srv.fetch(job, "reference", out / "upload_reference") if job.get("has_reference") else None
    seed = 9100 + 37 * int(job.get("attempt", 1))
    try:
        return B.build(out, work, design=design, describe=job["description"],  # 13:3:1j: with a design, it names what it shows
                       reference=reference, seed=seed)
    finally:
        if reference is not None:
            reference.unlink(missing_ok=True)  # 13:3:1b: the human's photo is not kept


def bake_atlases(job: dict, kit_dir: Path, work: Path, log=print) -> bool:
    """13:14:3l: the new kit's two film atlases, baked and published as `kit-<job id>`; a failure is only logged (the
    kit stays ready, and its dates fail with the missing name until `film.bake --ref` is run for it)."""
    bucket = os.environ.get("DMA_GCS_BUCKET")
    if not bucket:
        return False
    try:
        from ..film import bake

        bake.publish_kit(kit_dir, f"kit-{job['job_id']}", bucket, work / ".kit_cache", log)
        return True
    except Exception as e:  # noqa: BLE001 - the kit is already delivered
        traceback.print_exc()
        log(f"  film atlases not baked: {type(e).__name__}: {e}")
        return False


def serve(srv: Server, work: Path, root: Path, once: bool = False, sleep=time.sleep, drain: bool = False) -> int:
    backoff = POLL_SECONDS
    while True:
        try:
            job = srv.claim()
        except httpx.HTTPError as e:
            print(f"claim failed ({e}); retrying in {backoff} s", flush=True)
            if once:
                return 1
            sleep(backoff)
            backoff = min(backoff * 2, MAX_BACKOFF_SECONDS)
            continue
        backoff = POLL_SECONDS
        if job:
            print(f"kit {job['job_id']} ({job['kind']})", flush=True)
            try:
                z = run_job(srv, job, work, root)
                srv.upload(job, z)
                print("  uploaded", flush=True)
                bake_atlases(job, z.parent, work)
            except M.KitRejected as e:
                print(f"  rejected: {e}", flush=True)
                srv.fail(job, str(e), rejected=True)
            except Exception as e:  # report and keep serving the queue
                traceback.print_exc()
                srv.fail(job, f"{type(e).__name__}: {e}", rejected=False)
        if once or (drain and not job):
            return 0
        if not job:
            sleep(POLL_SECONDS)


def main(argv: list[str] | None = None) -> int:
    import argparse

    ap = argparse.ArgumentParser(prog="studio kit worker", description="character kit worker (Bible 13:3:1d)")
    ap.add_argument("--work", type=Path, required=True, help="the style test's art folder (5:4:20)")
    ap.add_argument("--root", type=Path, default=Path.home() / "dma_kits")
    ap.add_argument("--drain", action="store_true", help="take jobs until the queue is empty, then exit (cloud job)")
    ap.add_argument("--once", action="store_true")
    a = ap.parse_args(argv)
    srv = Server(os.environ["DMA_SERVER_URL"], os.environ["DMA_WORKER_TOKEN"])
    return serve(srv, a.work, a.root, once=a.once, drain=a.drain)


if __name__ == "__main__":
    sys.exit(main())
