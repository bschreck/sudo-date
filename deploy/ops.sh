#!/bin/bash
# Implements 13:6:9, 13:6:9a — run one `dma-server` operator command against production in one step.
#
#   deploy/ops.sh <dma-server args…>             # e.g. deploy/ops.sh waitlist count; deploy/ops.sh invite send a@example.com
#   deploy/ops.sh --dry-run <dma-server args…>   # print the gcloud commands (secret names, never values); run nothing
#
# It copies the live dma-server service's image, plain environment and secret references into a one-off Cloud Run job
# (a unique name, /dma-server as the command, service account dma-server, no retries), runs it once, prints only that
# execution's output, exits with the command's status and deletes the job however it ends, Ctrl-C included.
# Overrides: DMA_GCP_ACCOUNT, DMA_GCP_PROJECT and DMA_GCP_REGION (us-central1; the defaults of the other two come
# from deploy/prod.env, 13:19:2a), DMA_OPS_SERVICE (dma-server), DMA_OPS_TIMEOUT (1800s), DMA_OPS_RUST_LOG (warn). Secrets are passed by reference
# only and plain values go through a private temporary file, so neither reaches the screen or the process list.
# Written for bash 3.2; needs gcloud and python3.
set -euo pipefail
. "$(dirname "$0")/config.sh"  # 13:19:2a
config_need DMA_GCP_PROJECT
P=$DMA_GCP_PROJECT
R=$DMA_GCP_REGION
ACCOUNT=$(config_account)
SERVICE=${DMA_OPS_SERVICE:-dma-server}
TIMEOUT=${DMA_OPS_TIMEOUT:-1800s}
POLL=${DMA_OPS_POLL_SECONDS:-3}
g() { gcloud --project="$P" ${ACCOUNT:+--account="$ACCOUNT"} --quiet "$@"; }

DRY=
[ "${1:-}" = --dry-run ] && { DRY=1; shift; }
[ $# -gt 0 ] || { echo "usage: deploy/ops.sh [--dry-run] <dma-server args…>   (Bible 13:6:9)" >&2; exit 2; }

TMP=$(mktemp -d)
chmod 700 "$TMP"
JOB=dma-ops-$(date -u +%Y%m%d-%H%M%S)-$(od -An -N3 -tx1 /dev/urandom | tr -d ' \n')
EXEC= CREATED= DONE=

cleanup() {
  local rc=$?
  trap - EXIT INT TERM
  if [ -n "$CREATED" ]; then
    if [ -n "$EXEC" ] && [ -z "$DONE" ]; then
      g run jobs executions cancel "$EXEC" --region="$R" >/dev/null 2>&1 || true
    fi
    if g run jobs delete "$JOB" --region="$R" >/dev/null 2>&1; then
      echo "== deleted job $JOB" >&2
    else
      echo "WARNING: could not delete job $JOB; delete it with: gcloud run jobs delete $JOB --region=$R" >&2
    fi
  fi
  rm -rf "$TMP"
  exit "$rc"
}
trap cleanup EXIT
trap 'echo "== interrupted" >&2; exit 130' INT TERM

# --- the live service's shape: image, service account, plain env (to a 0600 YAML file), secret references.
g run services describe "$SERVICE" --region="$R" --format=json >"$TMP/service.json"
python3 - "$TMP" <<'PY'
import json, os, sys
tmp = sys.argv[1]
svc = json.load(open(os.path.join(tmp, "service.json")))
spec = svc["spec"]["template"]["spec"]
c = spec["containers"][0]
plain, secrets, names = {}, [], []
for e in c.get("env", []):
    ref = (e.get("valueFrom") or {}).get("secretKeyRef")
    if ref:
        secrets.append("%s=%s:%s" % (e["name"], ref["name"], ref.get("key") or "latest"))
    elif "value" in e:
        plain[e["name"]] = e["value"]
# 13:6:9a: an operator command prints only warnings and errors unless DMA_OPS_RUST_LOG says otherwise.
plain["RUST_LOG"] = os.environ.get("DMA_OPS_RUST_LOG") or "warn"
fd = os.open(os.path.join(tmp, "env.yaml"), os.O_WRONLY | os.O_CREAT | os.O_TRUNC, 0o600)
with os.fdopen(fd, "w") as f:
    for k, v in plain.items():
        f.write("%s: %s\n" % (k, json.dumps(v)))  # JSON strings are valid YAML scalars
open(os.path.join(tmp, "image"), "w").write(c["image"])
open(os.path.join(tmp, "sa"), "w").write(spec.get("serviceAccountName") or "")
open(os.path.join(tmp, "secrets"), "w").write(",".join(secrets))
open(os.path.join(tmp, "plain_names"), "w").write(" ".join(plain))
lim = (c.get("resources") or {}).get("limits") or {}
open(os.path.join(tmp, "cpu"), "w").write(lim.get("cpu") or "1")
open(os.path.join(tmp, "memory"), "w").write(lim.get("memory") or "1Gi")
PY
IMAGE=$(cat "$TMP/image") SA=$(cat "$TMP/sa") SECRETS=$(cat "$TMP/secrets")
CPU=$(cat "$TMP/cpu") MEMORY=$(cat "$TMP/memory")
[ -n "$SA" ] || SA=dma-server@$P.iam.gserviceaccount.com

# --- the arguments, joined with a delimiter none of them contains (gcloud's ^DELIM^ list syntax).
DELIM=
for d in '|' '~' '#' '%' '!' ';'; do
  hit=; for a in "$@"; do case $a in *"$d"*) hit=1 ;; esac; done
  [ -z "$hit" ] && { DELIM=$d; break; }
done
[ -n "$DELIM" ] || { echo "the arguments use every delimiter ops.sh knows; run the job by hand" >&2; exit 2; }
ARGS="^$DELIM^$(IFS="$DELIM"; echo "$*")"

CREATE=(run jobs create "$JOB" --region="$R" --image="$IMAGE" --command=/dma-server --args="$ARGS"
  --service-account="$SA" --max-retries=0 --tasks=1 --task-timeout="$TIMEOUT" --cpu="$CPU" --memory="$MEMORY"
  --env-vars-file="$TMP/env.yaml")
[ -n "$SECRETS" ] && CREATE+=(--set-secrets="$SECRETS")

if [ -n "$DRY" ]; then
  echo "# dry run (Bible 13:6:9): nothing is created. Plain values come from the live $SERVICE service at run time."
  echo "# plain env: $(cat "$TMP/plain_names")"
  printf 'gcloud --project=%s %s--quiet' "$P" "${ACCOUNT:+--account=$ACCOUNT }"
  for a in "${CREATE[@]}"; do
    case $a in --env-vars-file=*) a="--env-vars-file=<live $SERVICE plain env>" ;; esac
    printf ' %q' "$a"
  done
  echo
  echo "gcloud … run jobs execute $JOB --region=$R --async"
  echo "gcloud … logging read (this execution's stdout and stderr only)"
  echo "gcloud … run jobs delete $JOB --region=$R"
  exit 0
fi

echo "== job $JOB: dma-server $* (image ${IMAGE##*/})" >&2
g "${CREATE[@]}" >/dev/null 2>"$TMP/create.err" ||
  { CREATED=1; cat "$TMP/create.err" >&2; echo "could not create the job" >&2; exit 1; }
CREATED=1
g run jobs execute "$JOB" --region="$R" --async >/dev/null 2>"$TMP/exec.err" ||
  { cat "$TMP/exec.err" >&2; echo "could not start the job" >&2; exit 1; }
for _ in 1 2 3 4 5 6 7 8 9 10; do
  EXEC=$(g run jobs executions list --job="$JOB" --region="$R" --format='value(metadata.name)' 2>/dev/null | head -1)
  [ -n "$EXEC" ] && break; sleep 1
done
[ -n "$EXEC" ] || { echo "the execution of $JOB did not appear" >&2; exit 1; }
echo "== execution $EXEC" >&2

# --- this execution's own output, in order, each line once.
: >"$TMP/seen"
FILTER="resource.type=\"cloud_run_job\" AND resource.labels.job_name=\"$JOB\" AND labels.\"run.googleapis.com/execution_name\"=\"$EXEC\" AND (logName=\"projects/$P/logs/run.googleapis.com%2Fstdout\" OR logName=\"projects/$P/logs/run.googleapis.com%2Fstderr\")"
print_new() {
  g logging read "$FILTER" --order=asc --limit=5000 --format=json 2>/dev/null >"$TMP/logs.json" || return 0
  python3 - "$TMP" <<'PY'
import json, os, sys
tmp = sys.argv[1]
seen_path = os.path.join(tmp, "seen")
seen = set(open(seen_path).read().split())
try:
    entries = json.load(open(os.path.join(tmp, "logs.json")))
except ValueError:
    entries = []
new = []
for e in entries:
    i = e.get("insertId")
    if not i or i in seen:
        continue
    seen.add(i)
    new.append(i)
    text = e.get("textPayload")
    if text is None:
        text = json.dumps(e.get("jsonPayload") or {})
    out = sys.stderr if e.get("logName", "").endswith("stderr") else sys.stdout
    out.write(text.rstrip("\n") + "\n")
    out.flush()
with open(seen_path, "a") as f:
    for i in new:
        f.write(i + "\n")
print(len(new), file=open(os.path.join(tmp, "new_count"), "w"))
PY
}

STATUS=
while :; do
  print_new
  g run jobs executions describe "$EXEC" --region="$R" --format=json >"$TMP/exec.json" 2>/dev/null || true
  STATUS=$(python3 -c '
import json, sys
try:
    s = json.load(open(sys.argv[1])).get("status", {})
except ValueError:
    sys.exit()
if s.get("completionTime") or s.get("succeededCount") or s.get("failedCount") or s.get("cancelledCount"):
    print("ok" if s.get("succeededCount") else "failed")
' "$TMP/exec.json")
  [ -n "$STATUS" ] && break
  sleep "$POLL"
done
DONE=1
# Logs arrive a little after the container exits: read until two quiet rounds in a row.
quiet=0
while [ "$quiet" -lt 2 ]; do
  sleep "$POLL"; print_new
  if [ "$(cat "$TMP/new_count" 2>/dev/null || echo 0)" = 0 ]; then quiet=$((quiet + 1)); else quiet=0; fi
done

[ -s "$TMP/seen" ] || echo "== (the command printed nothing)" >&2
if [ "$STATUS" = ok ]; then
  echo "== $EXEC succeeded" >&2
  exit 0
fi
# The container's own exit code: its "Container called exit(N)." line, else the execution's failure message.
g logging read "resource.type=\"cloud_run_job\" AND resource.labels.job_name=\"$JOB\" AND logName=\"projects/$P/logs/run.googleapis.com%2Fvarlog%2Fsystem\"" \
  --limit=50 --format=json >"$TMP/system.json" 2>/dev/null || echo '[]' >"$TMP/system.json"
RC=$(python3 -c '
import json, re, sys
def load(p):
    try:
        return json.load(open(p))
    except ValueError:
        return {}
text = " ".join(e.get("textPayload") or "" for e in (load(sys.argv[2]) or []))
s = (load(sys.argv[1]) or {}).get("status", {})
text += " " + " ".join(c.get("message", "") for c in s.get("conditions", []))
m = re.search(r"exit\((\d+)\)", text) or re.search(r"exit(?:ed with an exit)? code (?:of )?(\d+)", text)
print(m.group(1) if m and m.group(1) != "0" else 1)
' "$TMP/exec.json" "$TMP/system.json")
echo "== $EXEC failed (exit $RC)" >&2
exit "$RC"
