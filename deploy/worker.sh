#!/bin/sh
# Implements 13:6:1a, 13:14:10n — one cloud worker run: fetch the art and music the kit build uses, then drain the kit
# queue. Dates are drawn by the film renderer (13:14:5k); the Python render was removed at milestone 9.
set -eu
WORK=/tmp/work
mkdir -p "$WORK" /tmp/kits /app/studio/.cache/music 2>/dev/null || true
python -m dma_studio.cloud sync "$DMA_GCS_BUCKET" art/work "$WORK"
python -m dma_studio.cloud sync "$DMA_GCS_BUCKET" art/music /tmp/music
export DMA_MUSIC_DIR=/tmp/music
# The kit spend ledger lives in the bucket so the cap (13:3:1d) holds across runs.
python -m dma_studio.cloud get "$DMA_GCS_BUCKET" state/ledger.jsonl /app/studio/ledger.jsonl
export DMA_LEDGER_BUCKET="$DMA_GCS_BUCKET"  # every paid call reserves in the bucket ledger first (generation-checked)
python -m dma_studio.kit.worker --work "$WORK" --root /tmp/kits --drain
