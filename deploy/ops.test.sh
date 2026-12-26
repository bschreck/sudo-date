#!/bin/bash
# Implements 13:6:9a — checks deploy/ops.sh's argument and environment assembly, its exit status and its clean-up
# against a stubbed gcloud. Runs nothing remote; needs bash, python3.
set -uo pipefail
# 13:19:2a: the project and account as deploy/prod.env or a self-hoster's environment would give them.
export DMA_GCP_PROJECT=test-project-1 DMA_DEFAULT_GCP_ACCOUNT=ops@example.com
unset DMA_GCP_ACCOUNT
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap '[ -n "${KEEP:-}" ] || rm -rf "$WORK"' EXIT
mkdir -p "$WORK/bin"
export STUB_DIR=$WORK DMA_OPS_POLL_SECONDS=0
PASS=0 FAIL=0
check() {  # name want got
  if [ "$2" = "$3" ]; then PASS=$((PASS + 1)); echo "ok   $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1: want '$2', got '$3'"; fi
}
has() { grep -qF -- "$2" "$1" && echo yes || echo no; }

# The live service: a plain value with a comma and quotes, a personal address, and two secret references.
cat >"$WORK/service.json" <<'EOF'
{"spec": {"template": {"spec": {"serviceAccountName": "dma-server@proj.iam.gserviceaccount.com",
  "containers": [{"image": "reg/dma/dma-server:abc123def456", "resources": {"limits": {"cpu": "2", "memory": "2Gi"}},
  "env": [
    {"name": "DMA_FIRESTORE_PROJECT", "value": "proj"},
    {"name": "DMA_COMP_EMAILS", "value": "private@example.com,other \"quoted\"@example.com"},
    {"name": "RUST_LOG", "value": "info"},
    {"name": "RESEND_API_KEY", "valueFrom": {"secretKeyRef": {"name": "resend-api-key", "key": "latest"}}},
    {"name": "DMA_BAN_HASH_KEY_HEX", "valueFrom": {"secretKeyRef": {"name": "dma-ban-hash-key", "key": "3"}}}
  ]}]}}}}
EOF

# The stub: records every call (one line, args joined by a tab), keeps a copy of the env file, answers by verb.
cat >"$WORK/bin/gcloud" <<'EOF'
#!/bin/bash
D=$STUB_DIR
(IFS=$'\t'; echo "$*") >>"$D/calls"
all=" $* "
case $all in
  *" run services describe "*) cat "$D/service.json" ;;
  *" run jobs create "*)
    for a in "$@"; do case $a in --env-vars-file=*) f=${a#*=}; cp "$f" "$D/env.yaml"; stat -f %Lp "$f" 2>/dev/null >"$D/env.mode" || stat -c %a "$f" >"$D/env.mode"; esac; done
    if [ -n "${STUB_CREATE_FAIL:-}" ]; then echo "create refused" >&2; exit 1; fi ;;
  *" run jobs execute "*) ;;
  *" run jobs executions list "*) echo exec-1 ;;
  *" run jobs executions describe "*)
    [ -n "${STUB_HANG:-}" ] && { echo '{"status": {}}'; exit 0; }
    if [ "${STUB_RESULT:-ok}" = ok ]; then echo '{"status": {"completionTime": "t", "succeededCount": 1}}'
    else echo '{"status": {"completionTime": "t", "failedCount": 1, "conditions": [{"message": "Task failed"}]}}'; fi ;;
  *" logging read "*varlog*) echo '[{"insertId": "s1", "textPayload": "Container called exit('"${STUB_RESULT:-0}"')."}]' ;;
  *" logging read "*)
    echo '[{"insertId": "a", "logName": "projects/p/logs/run.googleapis.com%2Fstdout", "textPayload": "line one"},
           {"insertId": "b", "logName": "projects/p/logs/run.googleapis.com%2Fstderr", "textPayload": "warn two"}]' ;;
  *" run jobs executions cancel "*|*" run jobs delete "*) ;;
  *) echo "stub: unexpected $*" >&2; exit 9 ;;
esac
EOF
chmod +x "$WORK/bin/gcloud"
export PATH=$WORK/bin:$PATH
run() { rm -f "$WORK/calls" "$WORK/env.yaml"; /bin/bash "$HERE/ops.sh" "$@" >"$WORK/out" 2>"$WORK/err"; echo $?; }
call() { grep -F -- "$(printf '%s' "$1" | tr ' ' '\t')" "$WORK/calls" | head -1; }

# --- usage
rc=$(run); check "no arguments is a usage error" 2 "$rc"

# --- success: the job matches the live service, output is the execution's, the job is deleted.
rc=$(run invite send a@example.com --days 7)
check "success exits 0" 0 "$rc"
C=$(call "run jobs create")
case $C in *$'\t'dma-ops-*) r=yes ;; *) r=no ;; esac; check "job name is dma-ops-<unique>" yes "$r"
for want in --project=test-project-1 --account=ops@example.com --region=us-central1 \
  --image=reg/dma/dma-server:abc123def456 --command=/dma-server '--args=^|^invite|send|a@example.com|--days|7' \
  --service-account=dma-server@proj.iam.gserviceaccount.com --max-retries=0 --tasks=1 --cpu=2 --memory=2Gi \
  --set-secrets=RESEND_API_KEY=resend-api-key:latest,DMA_BAN_HASH_KEY_HEX=dma-ban-hash-key:3; do
  case $'\t'"$C"$'\t' in *$'\t'"$want"$'\t'*) r=yes ;; *) r=no ;; esac
  check "create has $want" yes "$r"
done
check "env file is private (0600)" 600 "$(cat "$WORK/env.mode")"
check "env file has the plain project" yes "$(has "$WORK/env.yaml" 'DMA_FIRESTORE_PROJECT: "proj"')"
check "env file keeps a value with a comma and quotes" yes \
  "$(has "$WORK/env.yaml" 'DMA_COMP_EMAILS: "private@example.com,other \"quoted\"@example.com"')"
check "env file sets RUST_LOG to warn" yes "$(has "$WORK/env.yaml" 'RUST_LOG: "warn"')"
check "env file has no secret names" no "$(has "$WORK/env.yaml" RESEND_API_KEY)"
check "stdout is the execution's stdout" "line one" "$(cat "$WORK/out")"
check "stderr carries the execution's stderr" yes "$(has "$WORK/err" 'warn two')"
check "each log line printed once" 1 "$(grep -c 'line one' "$WORK/out")"
check "logs are filtered by this execution" yes "$(has "$WORK/calls" 'execution_name"="exec-1"')"
check "job deleted" yes "$(has "$WORK/calls" 'run	jobs	delete	dma-ops-')"
check "no cancel after a finished run" no "$(has "$WORK/calls" 'executions	cancel')"
check "no plain value on screen" no "$(cat "$WORK/out" "$WORK/err" | grep -qF private@example.com && echo yes || echo no)"
check "no plain value on the command line" no "$(has "$WORK/calls" private@example.com)"

# --- a delimiter the arguments do not contain
run waitlist remove 'odd|name@example.com' >/dev/null
case $(call "run jobs create") in *'--args=^~^waitlist~remove~odd|name@example.com'*) r=yes ;; *) r=no ;; esac
check "args containing | use ~ as the delimiter" yes "$r"

# --- failure: the command's own exit code, and the job still deleted
rc=$(STUB_RESULT=3 run moderation list)
check "failure exits with the container's code" 3 "$rc"
check "failed job deleted" yes "$(has "$WORK/calls" 'run	jobs	delete	dma-ops-')"

# --- create refused: nonzero, and the delete is still tried
rc=$(STUB_CREATE_FAIL=1 run waitlist count)
check "create failure exits 1" 1 "$rc"
check "create failure still tries the delete" yes "$(has "$WORK/calls" 'run	jobs	delete	dma-ops-')"

# --- interrupted while running: cancel the execution, delete the job, exit 130
rm -f "$WORK/calls"
STUB_HANG=1 DMA_OPS_POLL_SECONDS=0.2 /bin/bash "$HERE/ops.sh" waitlist count >/dev/null 2>"$WORK/err" &
PID=$!
for _ in $(seq 1 100); do grep -q 'executions	describe' "$WORK/calls" 2>/dev/null && break; sleep 0.1; done
kill -TERM "$PID"; wait "$PID"; rc=$?
check "interrupt exits 130" 130 "$rc"
check "interrupt cancels the execution" yes "$(has "$WORK/calls" 'executions	cancel	exec-1')"
check "interrupt deletes the job" yes "$(has "$WORK/calls" 'run	jobs	delete	dma-ops-')"

# --- overrides by environment
DMA_GCP_PROJECT=other-proj DMA_GCP_REGION=europe-west1 DMA_GCP_ACCOUNT= run waitlist count >/dev/null
C=$(call "run jobs create")
case $C in *--project=other-proj*--region=europe-west1*) r=yes ;; *) r=no ;; esac
check "project and region overrides" yes "$r"
case $C in *--account=*) r=yes ;; *) r=no ;; esac
check "empty DMA_GCP_ACCOUNT drops --account" no "$r"

# --- dry run: prints the command with secret names, creates nothing, no plain values
rc=$(run --dry-run invite send a@example.com)
check "dry run exits 0" 0 "$rc"
check "dry run creates nothing" no "$(has "$WORK/calls" 'jobs	create')"
check "dry run names the secrets" yes "$(has "$WORK/out" 'RESEND_API_KEY=resend-api-key:latest')"
check "dry run shows no plain value" no "$(has "$WORK/out" private@example.com)"

echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
