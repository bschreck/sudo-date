"""Implements 13:6:1b, 13:4:2c, 13:14:3l — fetch the renderer's art and music from the private bucket in a cloud worker, with the
service account token from the metadata server (no gcloud in the worker image).

Run: python -m dma_studio.cloud sync BUCKET PREFIX DEST
     python -m dma_studio.cloud get BUCKET OBJECT FILE   (a missing object leaves FILE alone)
     python -m dma_studio.cloud put BUCKET OBJECT FILE   (keeps the kit spend ledger between runs)
"""

from __future__ import annotations

import os
import subprocess
import sys
import urllib.parse
from pathlib import Path

import httpx

META = "http://metadata.google.internal/computeMetadata/v1/instance/service-accounts/default/token"


def token() -> str:
    """The metadata server's token in the cloud; off it (13:14:3l: `deploy/upload-art.sh` on the Pro),
    `DMA_GCP_ACCESS_TOKEN` or the signed-in gcloud's (`DMA_GCP_ACCOUNT` picks the account)."""
    if os.environ.get("DMA_GCP_ACCESS_TOKEN"):
        return os.environ["DMA_GCP_ACCESS_TOKEN"]
    try:
        return httpx.get(META, headers={"Metadata-Flavor": "Google"}, timeout=3).json()["access_token"]
    except httpx.HTTPError:
        acct = [f"--account={os.environ['DMA_GCP_ACCOUNT']}"] if os.environ.get("DMA_GCP_ACCOUNT") else []
        return subprocess.run(["gcloud", "auth", "print-access-token", *acct], check=True, capture_output=True,
                              text=True).stdout.strip()


def sync(bucket: str, prefix: str, dest: Path) -> int:
    """Copy every object under `prefix` into `dest`, keeping the rest of its path; skips files already the right size."""
    h = {"Authorization": f"Bearer {token()}"}
    n, page = 0, None
    prefix = prefix.rstrip("/") + "/"
    with httpx.Client(headers=h, timeout=300) as c:
        while True:
            params = {"prefix": prefix, "fields": "items(name,size),nextPageToken"}
            if page:
                params["pageToken"] = page
            r = c.get(f"https://storage.googleapis.com/storage/v1/b/{bucket}/o", params=params)
            r.raise_for_status()
            body = r.json()
            for it in body.get("items", []):
                rel = it["name"][len(prefix):]
                if not rel or rel.endswith("/") or ".." in Path(rel).parts:
                    continue
                out = dest / rel
                if out.exists() and out.stat().st_size == int(it["size"]):
                    continue
                out.parent.mkdir(parents=True, exist_ok=True)
                q = urllib.parse.quote(it["name"], safe="")
                with c.stream("GET", f"https://storage.googleapis.com/storage/v1/b/{bucket}/o/{q}", params={"alt": "media"}) as s:
                    s.raise_for_status()
                    with open(out, "wb") as f:
                        for chunk in s.iter_bytes():
                            f.write(chunk)
                n += 1
            page = body.get("nextPageToken")
            if not page:
                return n


def names(bucket: str, prefix: str) -> list[str]:
    """Every object name under `prefix` (13:4:2c: a render's checkpoints)."""
    h = {"Authorization": f"Bearer {token()}"}
    out, page = [], None
    with httpx.Client(headers=h, timeout=60) as c:
        while True:
            params = {"prefix": prefix, "fields": "items(name),nextPageToken"}
            if page:
                params["pageToken"] = page
            r = c.get(f"https://storage.googleapis.com/storage/v1/b/{bucket}/o", params=params)
            r.raise_for_status()
            body = r.json()
            out += [it["name"] for it in body.get("items", [])]
            page = body.get("nextPageToken")
            if not page:
                return out


def get(bucket: str, name: str, dest: Path) -> bool:
    q = urllib.parse.quote(name, safe="")
    r = httpx.get(f"https://storage.googleapis.com/storage/v1/b/{bucket}/o/{q}", params={"alt": "media"},
                  headers={"Authorization": f"Bearer {token()}"}, timeout=120)
    if r.status_code == 404:
        return False
    r.raise_for_status()
    dest.parent.mkdir(parents=True, exist_ok=True)
    dest.write_bytes(r.content)
    return True


class Conflict(Exception):
    """The object changed since it was read (a generation precondition failed)."""


def read_versioned(bucket: str, name: str) -> tuple[bytes, int]:
    """The object's bytes and generation; (b"", 0) when it does not exist (generation 0 means "must not exist")."""
    q = urllib.parse.quote(name, safe="")
    h = {"Authorization": f"Bearer {token()}"}
    r = httpx.get(f"https://storage.googleapis.com/storage/v1/b/{bucket}/o/{q}", headers=h, timeout=60)
    if r.status_code == 404:
        return b"", 0
    r.raise_for_status()
    gen = int(r.json()["generation"])
    r = httpx.get(f"https://storage.googleapis.com/storage/v1/b/{bucket}/o/{q}",
                  params={"alt": "media", "generation": gen}, headers=h, timeout=120)
    r.raise_for_status()
    return r.content, gen


def write_if_generation(bucket: str, name: str, data: bytes, generation: int) -> None:
    """Write only if the object is still at `generation` (0: still absent); raises Conflict otherwise."""
    r = httpx.post(f"https://storage.googleapis.com/upload/storage/v1/b/{bucket}/o",
                   params={"uploadType": "media", "name": name, "ifGenerationMatch": generation}, content=data,
                   headers={"Authorization": f"Bearer {token()}", "Content-Type": "application/octet-stream"}, timeout=120)
    if r.status_code == 412:
        raise Conflict(name)
    r.raise_for_status()


def put(bucket: str, name: str, src: Path) -> None:
    if not src.exists():
        return
    r = httpx.post(f"https://storage.googleapis.com/upload/storage/v1/b/{bucket}/o",
                   params={"uploadType": "media", "name": name}, content=src.read_bytes(),
                   headers={"Authorization": f"Bearer {token()}", "Content-Type": "application/octet-stream"}, timeout=120)
    r.raise_for_status()


if __name__ == "__main__":
    cmd = sys.argv[1] if len(sys.argv) == 5 else ""
    if cmd == "sync":
        print(f"{sync(sys.argv[2], sys.argv[3], Path(sys.argv[4]))} files")
    elif cmd == "get":
        print("fetched" if get(sys.argv[2], sys.argv[3], Path(sys.argv[4])) else "none yet")
    elif cmd == "put":
        put(sys.argv[2], sys.argv[3], Path(sys.argv[4]))
    else:
        print(__doc__, file=sys.stderr)
        sys.exit(2)
