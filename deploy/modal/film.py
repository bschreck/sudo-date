# Implements 13:14:7p, 13:14:7o, 13:14:7g, 13:14:7h, 13:6:8b — the film worker on Modal: the very `dma-film` image Cloud
# Build pushed for the Cloud Run jobs (deploy/film.Dockerfile; Python added only because Modal's runner needs it),
# pulled from Artifact Registry with the Modal secret `dma-artifact-reader`, run on one NVIDIA GPU with
# `DMA_FILM_BACKEND=gpu` and NVENC, started by the server's `modal` dispatcher through the `start` endpoint.
#
#   DMA_FILM_IMAGE=<region>-docker.pkg.dev/<project>/dma/dma-film:<tag> \
#     modal deploy deploy/modal/film.py   (deploy/deploy.sh does this when the chain has `modal`; it prints the start URL,
#     which deploy.sh takes as DMA_FILM_MODAL_URL, 13:19:2a)
#
# `start` takes `{kind, date_id, ticket, server}` (13:14:7g) with the workspace's Modal API token in two headers, spawns
# `work` with that token and answers at once; `work` runs `dma-film work` with the ticket, exactly as the
# Cloud Run job does, and exits when the date is drawn. Nothing is stored with Modal: the ticket arrives with the
# request and is never printed, the worker reads and writes through the server's links (13:14:7h).
import os
import re
import subprocess

import modal

# 13:6:8b: the image the deploy's Cloud Build pushed; Modal builds nothing itself. Inside a container the image is not
# defined again, so the name only matters when deploying.
FILM_IMAGE = os.environ.get("DMA_FILM_IMAGE", "")
if modal.is_local() and not FILM_IMAGE:
    raise SystemExit("set DMA_FILM_IMAGE to the dma-film image to run, e.g. .../dma/dma-film:<tag> (deploy/deploy.sh does)")
# 13:14:7o: each try takes the first of its list Modal has free. A whole date is over in about a minute on any of them,
# so the fastest comes first (A10G 462 frames a second, L4 335, T4 265, for about 0.02 USD a 15-minute date each); a
# stretch or a stream holds its GPU while the date goes on, so the cheapest by the hour comes first.
GPUS_WHOLE = os.environ.get("DMA_FILM_MODAL_GPUS_WHOLE", "A10G,L4,T4").split(",")
GPUS_LIVE = os.environ.get("DMA_FILM_MODAL_GPUS_LIVE", "T4,L4,A10G").split(",")
# 13:14:7g: the kinds the server sends, exactly `film::KINDS` in crates/dma-server/src/film.rs (tests/film.rs reads this
# line and compares). `stay` is a stream's try; a stretch or a stream runs on `work_live`, a whole date on `work`.
KINDS = {"stretch", "stay", "whole"}

app = modal.App("dma-film")

image = (
    modal.Image.from_gcp_artifact_registry(
        FILM_IMAGE or "unused-in-container",
        secret=modal.Secret.from_name("dma-artifact-reader"),
        add_python="3.12",
    )
    # Modal runs the function itself, as root, in the image's working directory.
    .dockerfile_commands(["USER root", "ENTRYPOINT []"])
    .env({"DMA_FILM_BACKEND": "gpu", "DMA_FILM_CODEC": "auto"})
)
endpoint_image = modal.Image.debian_slim(python_version="3.12").pip_install("fastapi[standard]")
with endpoint_image.imports():
    from fastapi import Request


def run(kind: str, date_id: str, ticket: str, server: str) -> int:
    """One date, then exit (`dma-film work` with `DMA_FILM_TICKET`, 13:14:7j)."""
    env = dict(os.environ, DMA_FILM_TICKET=ticket, DMA_FILM_KIND=kind, DMA_SERVER_URL=server)
    return subprocess.run(["dma-film", "work"], env=env, cwd="/tmp").returncode


# Two cores and 8 GiB: the GPU draws, and the sample date drew as fast on 2 cores as on 8 (13:14:7o).
SHAPE = dict(image=image, cpu=2.0, memory=8192, timeout=4 * 3600, retries=0, max_containers=20)


@app.function(gpu=GPUS_WHOLE, **SHAPE)
def work(kind: str, date_id: str, ticket: str, server: str) -> int:
    return run(kind, date_id, ticket, server)


@app.function(gpu=GPUS_LIVE, **SHAPE)
def work_live(kind: str, date_id: str, ticket: str, server: str) -> int:
    return run(kind, date_id, ticket, server)


def check(body: dict) -> tuple[str, str, str, str]:
    """The start request's fields, or ValueError naming the bad one (never echoing the ticket)."""
    kind, date_id, ticket, server = (str(body.get(k, "")) for k in ("kind", "date_id", "ticket", "server"))
    if kind not in KINDS:
        raise ValueError("kind")
    if not re.fullmatch(r"[0-9a-fA-F-]{36}", date_id):
        raise ValueError("date_id")
    if not re.fullmatch(r"ft_[0-9a-fA-F-]{36}_[0-9a-f]{64}", ticket):
        raise ValueError("ticket")
    if not re.fullmatch(r"https://[A-Za-z0-9.-]+(:[0-9]+)?/?", server):
        raise ValueError("server")
    return kind, date_id, ticket, server.rstrip("/")


@app.function(image=endpoint_image, cpu=0.25, memory=256, min_containers=0)
@modal.fastapi_endpoint(method="POST")
async def start(request: "Request"):
    """Spawns `work` with the caller's own Modal API token (`X-Modal-Token-Id`, `X-Modal-Token-Secret`): the spawn is
    made by a client built from that token, so a call without a valid token of this workspace starts nothing, and no
    second key is made or kept (13:14:7o)."""
    from fastapi.responses import JSONResponse

    tid = request.headers.get("x-modal-token-id", "")
    tsec = request.headers.get("x-modal-token-secret", "")
    if not (tid.startswith("ak-") and tsec.startswith("as-")):
        return JSONResponse({"error": "unauthorized"}, status_code=401)
    try:
        kind, date_id, ticket, server = check(await request.json())
    except Exception as e:
        return JSONResponse({"error": f"bad {e}"}, status_code=400)
    try:
        client = await modal.Client.from_credentials.aio(tid, tsec)
        fn = modal.Function.from_name("dma-film", "work" if kind == "whole" else "work_live", client=client)
        call = await fn.spawn.aio(kind, date_id, ticket, server)
    except modal.exception.AuthError:
        return JSONResponse({"error": "unauthorized"}, status_code=401)
    except Exception as e:  # Modal could not take the call: the server tries its next dispatcher.
        print(f"could not start {kind} for {date_id}: {type(e).__name__}")
        return JSONResponse({"error": "unavailable"}, status_code=503)
    print(f"started {kind} for {date_id}: {call.object_id}")
    return {"call_id": call.object_id}
