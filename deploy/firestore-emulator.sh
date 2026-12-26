#!/bin/bash
# Implements 12:3:1c — runs the store contract suite and the dma-server integration tests against FirestoreStore
# on the local Firestore emulator (gcloud component `cloud-firestore-emulator`, Java 21 or newer). Each test uses
# a project id of its own, so the tests share one emulator without seeing each other's documents.
#
#   deploy/firestore-emulator.sh                  # every dma-server test file
#   deploy/firestore-emulator.sh --test store_contract   # extra arguments go to cargo test
set -euo pipefail
cd "$(dirname "$0")/.."

PORT=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
LOG=$(mktemp -t dma-firestore-emulator.XXXXXX)
gcloud emulators firestore start --host-port="127.0.0.1:$PORT" --database-mode=firestore-native >"$LOG" 2>&1 &
EMU=$!
cleanup() {
  # gcloud starts the Java emulator as a grandchild; stop it by its port.
  pkill -f "cloud-firestore-emulator.*--port=$PORT" 2>/dev/null || true
  kill "$EMU" 2>/dev/null || true
  wait "$EMU" 2>/dev/null || true
  rm -f "$LOG"
}
trap cleanup EXIT

for _ in $(seq 1 120); do
  if curl -fs "http://127.0.0.1:$PORT/" >/dev/null 2>&1; then break; fi
  if ! kill -0 "$EMU" 2>/dev/null; then cat "$LOG" >&2; echo "the emulator did not start" >&2; exit 1; fi
  sleep 0.5
done
curl -fs "http://127.0.0.1:$PORT/" >/dev/null || { cat "$LOG" >&2; echo "the emulator is not answering" >&2; exit 1; }
echo "firestore emulator on 127.0.0.1:$PORT"

export FIRESTORE_EMULATOR_HOST="127.0.0.1:$PORT"
export DMA_TEST_STORE=firestore
if [ $# -gt 0 ]; then
  cargo test -p dma-server "$@"
else
  cargo test -p dma-server --tests
fi
