#!/bin/bash
# Implements 13:6:10, 13:6:10b — sets up the worker-VM sweeper, idempotently: the dma-vm-sweeper service account
# (compute.instanceAdmin.v1 on the project, the Resend key and nothing else), the dma-vm-sweeper Cloud Run job
# (`dma-server vms sweep` in the given service image) and the Cloud Scheduler job that runs it every 15 minutes as
# dma-scheduler. deploy/deploy.sh runs it with each deploy's service image; run it alone to set the sweeper up once.
#
#   deploy/vm-sweeper.sh IMAGE          # e.g. <region>-docker.pkg.dev/<project>/dma/dma-server:<tag>
#   deploy/vm-sweeper.sh IMAGE --run    # and run the sweep once now, waiting for it
#
# Overrides: DMA_GCP_ACCOUNT, DMA_GCP_PROJECT, DMA_GCP_REGION, DMA_ALERT_EMAIL, DMA_EMAIL_FROM. Written for bash 3.2.
set -euo pipefail
[ $# -ge 1 ] || { sed -n '7,8p' "$0" | sed 's/^# //' >&2; exit 2; }
IMAGE=$1; RUN_NOW=; [ "${2:-}" = --run ] && RUN_NOW=1
. "$(dirname "$0")/config.sh"  # 13:19:2a
config_need DMA_GCP_PROJECT
P=$DMA_GCP_PROJECT
R=$DMA_GCP_REGION
ACCOUNT=$(config_account)
g() { gcloud --project="$P" ${ACCOUNT:+--account="$ACCOUNT"} --quiet "$@"; }
SA=dma-vm-sweeper@$P.iam.gserviceaccount.com
SA_SCHED=dma-scheduler@$P.iam.gserviceaccount.com

echo "== vm sweeper (13:6:10b): service account $SA"
g iam service-accounts describe "$SA" >/dev/null 2>&1 ||
  g iam service-accounts create dma-vm-sweeper --display-name="sudo.date worker-VM sweeper" >/dev/null
g iam service-accounts describe "$SA_SCHED" >/dev/null 2>&1 ||
  g iam service-accounts create dma-scheduler --display-name="sudo.date dma-scheduler" >/dev/null
# A just-made account takes a while to be bindable: retry each binding for up to two minutes.
retry() {
  local i
  for i in 1 2 3 4 5 6 7 8 9 10 11 12; do
    "$@" >/dev/null 2>&1 && return 0
    sleep 10
  done
  "$@" >/dev/null
}
retry g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA" --role=roles/compute.instanceAdmin.v1 \
  --condition=None
retry g secrets add-iam-policy-binding resend-api-key --member="serviceAccount:$SA" \
  --role=roles/secretmanager.secretAccessor

echo "== vm sweeper: Cloud Run job dma-vm-sweeper ($IMAGE)"
VERB=create; g run jobs describe dma-vm-sweeper --region="$R" >/dev/null 2>&1 && VERB=update
H=${DMA_PUBLIC_ORIGIN:-https://localhost}; H=${H#https://}; H=${H%%/*}; H=${H%%:*}
FROM=${DMA_EMAIL_FROM:-"sudo.date <dates@$H>"}
g run jobs "$VERB" dma-vm-sweeper --image="$IMAGE" --region="$R" --service-account="$SA" \
  --command=/dma-server --args=vms,sweep --cpu=1 --memory=512Mi --task-timeout=600 --max-retries=0 --tasks=1 \
  --set-env-vars="^|^DMA_VM_PROJECT=$P|DMA_ALERT_EMAIL=${DMA_ALERT_EMAIL:-}|DMA_EMAIL_FROM=$FROM|RUST_LOG=info" \
  --set-secrets=RESEND_API_KEY=resend-api-key:latest >/dev/null
g run jobs add-iam-policy-binding dma-vm-sweeper --region="$R" --member="serviceAccount:$SA_SCHED" \
  --role=roles/run.invoker >/dev/null

echo "== vm sweeper: Cloud Scheduler job dma-vm-sweeper, every 15 minutes as dma-scheduler"
URI=https://run.googleapis.com/v2/projects/$P/locations/$R/jobs/dma-vm-sweeper:run
if g scheduler jobs describe dma-vm-sweeper --location="$R" >/dev/null 2>&1; then
  V=update
else
  V=create
fi
g scheduler jobs "$V" http dma-vm-sweeper --location="$R" --schedule="*/15 * * * *" --time-zone=Etc/UTC --uri="$URI" \
  --http-method=POST --oauth-service-account-email="$SA_SCHED" \
  --oauth-token-scope=https://www.googleapis.com/auth/cloud-platform >/dev/null

if [ -n "$RUN_NOW" ]; then
  echo "== vm sweeper: running it once"
  g run jobs execute dma-vm-sweeper --region="$R" --wait
fi
