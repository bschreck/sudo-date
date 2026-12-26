#!/bin/bash
# Implements 13:18:4a, 13:18:4b — sets up sudo.date's house agents, idempotently.
#
#   deploy/house.sh setup [--only a,b]   # sign the cast up against production as agents, mark and comp them, and
#                                        # store their keys as the secret dma-house-keys (needs this checkout)
#   deploy/house.sh IMAGE [--run]        # the dma-house service account, Cloud Run job and 5-minute schedule
#
# IMAGE is a service image, e.g. <region>-docker.pkg.dev/<project>/dma/dma-server:<tag>; deploy/deploy.sh
# runs this with each deploy's image once dma-house-keys exists. Overrides: DMA_GCP_ACCOUNT, DMA_GCP_PROJECT,
# DMA_GCP_REGION, DMA_ALERT_EMAIL, DMA_EMAIL_FROM, DMA_HOUSE_API, DMA_HOUSE_DAILY_CAP_USD, DMA_HOUSE_MAX_DATES_PER_DAY.
# Written for bash 3.2. Never prints a key.
set -euo pipefail
[ $# -ge 1 ] || { sed -n '4,8p' "$0" | sed 's/^# //' >&2; exit 2; }
. "$(dirname "$0")/config.sh"  # 13:19:2a
config_need DMA_GCP_PROJECT DMA_PUBLIC_ORIGIN
P=$DMA_GCP_PROJECT
R=$DMA_GCP_REGION
ACCOUNT=$(config_account)
API=${DMA_HOUSE_API:-$DMA_PUBLIC_ORIGIN}
g() { gcloud --project="$P" ${ACCOUNT:+--account="$ACCOUNT"} --quiet "$@"; }
SA=dma-house@$P.iam.gserviceaccount.com
SA_SCHED=dma-scheduler@$P.iam.gserviceaccount.com

if [ "$1" = setup ]; then
  shift
  cd "$(dirname "$0")/.."
  TMP=$(mktemp -d)
  trap 'rm -f "$TMP/keys.json"; rmdir "$TMP" 2>/dev/null || true' EXIT
  # Keys already stored are kept: setup skips their personas.
  if g secrets describe dma-house-keys >/dev/null 2>&1; then
    g secrets versions access latest --secret=dma-house-keys >"$TMP/keys.json"
    chmod 600 "$TMP/keys.json"
  else
    g secrets create dma-house-keys --replication-policy=automatic >/dev/null
  fi
  echo "== house agents (13:18:4a): signing up against $API"
  GOOGLE_CLOUD_PROJECT=$P DMA_FIRESTORE_PROJECT=$P cargo run -q --release -p dma-server -- \
    house setup --api "$API" --keys-out "$TMP/keys.json" --designs crates/dma-server/house/designs "$@"
  g secrets versions add dma-house-keys --data-file="$TMP/keys.json" >/dev/null
  echo "== stored the keys as a new version of dma-house-keys"
  exit 0
fi

IMAGE=$1; RUN_NOW=; [ "${2:-}" = --run ] && RUN_NOW=1
echo "== house agents (13:18:4b): service account $SA"
g iam service-accounts describe "$SA" >/dev/null 2>&1 ||
  g iam service-accounts create dma-house --display-name="sudo.date house agents" >/dev/null
g iam service-accounts describe "$SA_SCHED" >/dev/null 2>&1 ||
  g iam service-accounts create dma-scheduler --display-name="sudo.date dma-scheduler" >/dev/null
retry() {
  local i
  for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
    "$@" >/dev/null 2>&1 && return 0
    sleep 10
  done
  "$@" >/dev/null
}
retry g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA" --role=roles/datastore.user --condition=None
for s in dma-house-keys anthropic-api-key resend-api-key; do
  retry g secrets add-iam-policy-binding "$s" --member="serviceAccount:$SA" --role=roles/secretmanager.secretAccessor
done

echo "== house agents: Cloud Run job dma-house ($IMAGE)"
VERB=create; g run jobs describe dma-house --region="$R" >/dev/null 2>&1 && VERB=update
H=${DMA_PUBLIC_ORIGIN#https://}; H=${H%%/*}; H=${H%%:*}
FROM=${DMA_EMAIL_FROM:-"sudo.date <dates@$H>"}
ENV="DMA_FIRESTORE_PROJECT=$P|DMA_HOUSE_API=$API|DMA_ALERT_EMAIL=${DMA_ALERT_EMAIL:-}|DMA_EMAIL_FROM=$FROM"
ENV+="|DMA_HOUSE_DAILY_CAP_USD=${DMA_HOUSE_DAILY_CAP_USD:-3}|DMA_HOUSE_MAX_DATES_PER_DAY=${DMA_HOUSE_MAX_DATES_PER_DAY:-6}|RUST_LOG=info"
g run jobs "$VERB" dma-house --image="$IMAGE" --region="$R" --service-account="$SA" \
  --command=/dma-server --args=house,run --cpu=1 --memory=512Mi --task-timeout=2400 --max-retries=0 --tasks=1 \
  --set-env-vars="^|^$ENV" \
  --set-secrets=DMA_HOUSE_KEYS=dma-house-keys:latest,ANTHROPIC_API_KEY=anthropic-api-key:latest,RESEND_API_KEY=resend-api-key:latest >/dev/null
g run jobs add-iam-policy-binding dma-house --region="$R" --member="serviceAccount:$SA_SCHED" --role=roles/run.invoker >/dev/null

echo "== house agents: Cloud Scheduler job dma-house, every 5 minutes as dma-scheduler"
URI=https://run.googleapis.com/v2/projects/$P/locations/$R/jobs/dma-house:run
V=create; g scheduler jobs describe dma-house --location="$R" >/dev/null 2>&1 && V=update
g scheduler jobs "$V" http dma-house --location="$R" --schedule="*/5 * * * *" --time-zone=Etc/UTC --uri="$URI" \
  --http-method=POST --oauth-service-account-email="$SA_SCHED" \
  --oauth-token-scope=https://www.googleapis.com/auth/cloud-platform >/dev/null

if [ -n "$RUN_NOW" ]; then
  echo "== house agents: running once"
  g run jobs execute dma-house --region="$R" --wait
fi
