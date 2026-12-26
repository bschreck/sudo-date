# Implements 13:6:1a, 13:14:3l, 13:14:10n — the cloud kit worker (a Cloud Run job; zstd packs the kits' film atlases): the
# studio's kit code and the drawing it bakes atlases with, with only the packages they import (no Blender, no TTS, no
# Audio2Face). Dates are drawn by `dma-film` since milestone 9.
# Implements 13:6:8a: base images come through the project's Docker Hub mirror, pinned by digest (deploy/bump-base-images.sh).
ARG MIRROR=docker.io  # or your registry's Docker Hub mirror
# python:3.13-slim
FROM ${MIRROR}/library/python@sha256:168d3a5d10f2152f8e8d77b6843ac82c22a846cfefeef7afdf9aa630404e82a7
RUN apt-get update && apt-get install -y --no-install-recommends ffmpeg fonts-dejavu-core zstd && rm -rf /var/lib/apt/lists/*
RUN pip install --no-cache-dir numpy scipy pillow opencv-python-headless httpx tomlkit pydantic
WORKDIR /app/studio
COPY studio/providers.toml ./providers.toml
COPY studio/src ./src
COPY deploy/worker.sh /app/worker.sh
ENV PYTHONPATH=/app/studio/src PYTHONUNBUFFERED=1
RUN mkdir -p /app/studio/.cache && chown -R nobody /app/studio
USER nobody
ENTRYPOINT ["sh", "/app/worker.sh"]
