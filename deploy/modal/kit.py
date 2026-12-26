# Implements 13:14:10u, 13:6:8b — the Rust kit worker on Modal: the very `dma-film` image Cloud Build pushed for the
# Cloud Run jobs (deploy/film.Dockerfile; Python added only because Modal's runner needs it), pulled from Artifact
# Registry with the Modal secret `dma-artifact-reader`, run on 2 CPUs and 4 GiB, one container per kit, started by the
# server's kit dispatcher (`DMA_KIT_DISPATCH=modal+cloud-run`) through the `start` endpoint.
#
#   DMA_FILM_IMAGE=<region>-docker.pkg.dev/<project>/dma/dma-film:<tag> \
#     modal deploy deploy/modal/kit.py   (deploy/deploy.sh does this when the chain has `modal`; it prints the start URL,
#     which deploy.sh takes as DMA_KIT_MODAL_URL, 13:19:2a)
#
# `start` takes `{job_id, ticket, server}` with the workspace's Modal API token in two headers, spawns `work` with that
# token and answers at once; `work` runs `dma-film kit work --once` with the ticket, which claims that kit alone and
# does everything through the server (its spend, its files, its atlases): nothing is stored with Modal, and the ticket
# arrives with the request and is never printed.
import os
import re
import subprocess

import modal

KIT_IMAGE = os.environ.get("DMA_FILM_IMAGE", "")
if modal.is_local() and not KIT_IMAGE:
    raise SystemExit("set DMA_FILM_IMAGE to the dma-film image to run, e.g. .../dma/dma-film:<tag> (deploy/deploy.sh does)")

app = modal.App("dma-kit")

image = (
    modal.Image.from_gcp_artifact_registry(
        KIT_IMAGE or "unused-in-container",
        secret=modal.Secret.from_name("dma-artifact-reader"),
        add_python="3.12",
    )
    .dockerfile_commands(["USER root", "ENTRYPOINT []"])
)
endpoint_image = modal.Image.debian_slim(python_version="3.12").pip_install("fastapi[standard]")
with endpoint_image.imports():
    from fastapi import Request


@app.function(image=image, cpu=2.0, memory=4096, timeout=3600, retries=0, max_containers=20)
def work(job_id: str, ticket: str, server: str) -> int:
    """One kit, then exit (`dma-film kit work --once` with `DMA_KIT_TICKET`, 13:14:10u)."""
    env = dict(os.environ, DMA_KIT_TICKET=ticket, DMA_SERVER_URL=server)
    return subprocess.run(["dma-film", "kit", "work", "--once", "--root", "/tmp/kits"], env=env, cwd="/tmp").returncode


def check(body: dict) -> tuple[str, str, str]:
    """The start request's fields, or ValueError naming the bad one (never echoing the ticket)."""
    job_id, ticket, server = (str(body.get(k, "")) for k in ("job_id", "ticket", "server"))
    if not re.fullmatch(r"[0-9a-fA-F-]{36}", job_id):
        raise ValueError("job_id")
    if not re.fullmatch(r"kt_[0-9a-fA-F-]{36}_[0-9a-f]{64}", ticket) or not ticket.startswith(f"kt_{job_id}_"):
        raise ValueError("ticket")
    if not re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]+)?/?", server):
        raise ValueError("server")
    return job_id, ticket, server.rstrip("/")


@app.function(image=endpoint_image, cpu=0.25, memory=256, min_containers=0)
@modal.fastapi_endpoint(method="POST")
async def start(request: "Request"):
    """Spawns `work` with the caller's own Modal API token, as deploy/modal/film.py's `start` does (13:14:7o)."""
    from fastapi.responses import JSONResponse

    tid = request.headers.get("x-modal-token-id", "")
    tsec = request.headers.get("x-modal-token-secret", "")
    if not (tid.startswith("ak-") and tsec.startswith("as-")):
        return JSONResponse({"error": "unauthorized"}, status_code=401)
    try:
        job_id, ticket, server = check(await request.json())
    except Exception as e:
        return JSONResponse({"error": f"bad {e}"}, status_code=400)
    try:
        client = await modal.Client.from_credentials.aio(tid, tsec)
        fn = modal.Function.from_name("dma-kit", "work", client=client)
        call = await fn.spawn.aio(job_id, ticket, server)
    except modal.exception.AuthError:
        return JSONResponse({"error": "unauthorized"}, status_code=401)
    except Exception as e:  # Modal could not take the call: the server tries its next dispatcher.
        print(f"could not start kit {job_id}: {type(e).__name__}")
        return JSONResponse({"error": "unavailable"}, status_code=503)
    print(f"started kit {job_id}: {call.object_id}")
    return {"call_id": call.object_id}
