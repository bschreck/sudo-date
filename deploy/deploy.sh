#!/bin/bash
# Implements 13:13:10l, 14:2:1d, 13:6:3a, 13:6:11b
# Implements 13:6:12, 13:6:12a, 13:6:12g, 13:13:10n — the images come from deploy/build.sh (built here, reused, or in Cloud Build as
# the fallback), and the sign-up harness tests the service image this deploy ships, by digest.
# Implements 13:14:7j, 13:14:8h, 13:14:8k, 13:6:1a, 13:4:2c, 13:6:1c, 13:12:2a, 13:12:2b, 13:6:5a, 13:6:6a, 13:6:7, 13:6:7a, 1:3:3, 12:1:2a, 12:1:2c, 12:1:4b, 12:1:4c, 13:8:7a, 13:5:3a, 13:7:8a, 13:15:5d, 13:14:7p, 13:14:7q, 13:14:7m, 13:6:3e, 13:7:9c, 13:13:10h, 13:13:10i, 13:13:10k, 13:7:11a, 13:6:8a, 13:6:8b, 13:6:10b, 13:6:7d — deploy the
# agent-only service to Google Cloud from a freshly fetched origin/main.
# Idempotent: rerun it for every deploy; every setup step runs every time, while the images build (13:6:7a). Needs
# gcloud signed in with an owner of the project; pass DMA_GCP_ACCOUNT=<account> to use that account and leave
# gcloud's active one alone. Never prints a secret value. Written for the bash 3.2 that macOS ships.
#
#   deploy/deploy.sh            # build images, deploy service + worker job + schedules
#   DMA_SKIP_BUILD=1 ...        # redeploy the images already built for this commit
#   DMA_BUILD=local|cloud ...   # where the service image is built (13:6:12a; unset: here at low priority unless the toolchain is missing)
#   DMA_E2E_WHERE=local|cloud   # where the sign-up checks run (13:13:10n; unset: here whenever it can)
#   DMA_SIGNUP_E2E=0|1 ...      # force the pre-deploy sign-up harness (13:13:10i) off or on
#   DMA_SIGNUP_SMOKE=0|1 ...    # force the production sign-up smoke afterwards (13:13:10h) off or on; unset, both
#                               # run exactly when the diff from the live commit touches deploy/signup-paths.txt
#                               # (13:13:10k; dry run: deploy/signup-decide.sh)
set -euo pipefail
# 13:19:2a: the project, origin and the operator's lists come from the environment or deploy/prod.env.
. "$(dirname "$0")/config.sh"
config_need DMA_GCP_PROJECT DMA_PUBLIC_ORIGIN
case $DMA_PUBLIC_ORIGIN in https://*) ;; *) echo "DMA_PUBLIC_ORIGIN must start with https:// (Bible 13:6:1c)" >&2; exit 2 ;; esac
P=$DMA_GCP_PROJECT
R=$DMA_GCP_REGION
ACCT=${DMA_GCP_ACCOUNT:+--account=$DMA_GCP_ACCOUNT}
g() { gcloud --project="$P" $ACCT --quiet "$@"; }
START=$SECONDS
step() { echo "== [+$((SECONDS - START))s] $*"; }
cd "$(dirname "$0")/.."

# --- 1:3:3: only a clean checkout of freshly fetched origin/main deploys.
git fetch -q origin main
if [ -n "$(git status --porcelain --untracked-files=no)" ] || [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
  echo "refusing: check out a clean, freshly fetched origin/main first (Bible 1:3:3)" >&2; exit 1
fi
TAG=$(git rev-parse --short=12 HEAD)
# 13:6:7d: one deploy at a time, and on every exit from here on the sweep is resumed and the lock let go.
. deploy/deploy-guard.sh
GUARD_LOCK=gs://$P-dma/deploy/lock
guard_install
guard_lock_take "$TAG" || exit 1
# 13:13:10k: the sign-up checks run exactly when this deploy changes sign-up, decided from the diff against the live
# commit; DMA_SIGNUP_E2E / DMA_SIGNUP_SMOKE = 0|1 force either way.
. deploy/signup-decide.sh
step "sign-up checks: deciding from the live commit"
signup_decide "$(signup_live_sha g)" HEAD
signup_apply_overrides || exit 2
signup_report
REPO=$R-docker.pkg.dev/$P/dma
CACHE=$R-docker.pkg.dev/$P/dma-cache
# 13:6:8a: base images come through this Docker Hub pull-through cache, never from Docker Hub directly.
MIRROR=$R-docker.pkg.dev/$P/dockerhub
BUCKET=$P-dma
SA_SERVER=dma-server@$P.iam.gserviceaccount.com
SA_WORKER=dma-worker@$P.iam.gserviceaccount.com
SA_SCHED=dma-scheduler@$P.iam.gserviceaccount.com
# 13:14:7j: the film worker runs as its own account, with no role on the bucket.
SA_FILM=dma-film@$P.iam.gserviceaccount.com
# 13:14:7m: a film VM on Compute Engine runs as its own account: it pulls the image, reads the ElevenLabs key, writes
# its logs and may delete only instances named dma-film-*, which is how it deletes itself.
SA_FILM_VM=dma-film-vm@$P.iam.gserviceaccount.com
TMP=$(mktemp -d)  # removed by guard_exit (13:6:7d)

# Waits for the given background pids; a failure prints that step's log and stops the deploy.
wait_all() {  # pid:log ...
  local item pid log fail=0
  for item in "$@"; do
    pid=${item%%:*} log=${item#*:}
    if ! wait "$pid"; then fail=1; echo "failed:" >&2; cat "$log" >&2; fi
  done
  [ "$fail" = 0 ] || exit 1
}

enable_apis() {
  g services enable run.googleapis.com firestore.googleapis.com cloudbuild.googleapis.com artifactregistry.googleapis.com \
    secretmanager.googleapis.com cloudscheduler.googleapis.com storage.googleapis.com iam.googleapis.com \
    compute.googleapis.com
}

# --- 13:6:7a: the build goes first; the repositories it pushes to must exist before it starts.
step "registry"
REPOS=$(g artifacts repositories list --location="$R" --format='value(name)' 2>/dev/null | sed 's#.*/##' || true)
if ! grep -qx dma <<<"$REPOS" || ! grep -qx dma-cache <<<"$REPOS" || ! grep -qx dockerhub <<<"$REPOS"; then
  enable_apis
  g artifacts repositories describe dma --location="$R" >/dev/null 2>&1 ||
    g artifacts repositories create dma --repository-format=docker --location="$R"
  # 13:6:5a: the build cache lives apart from the deployed images, and its cleanup policy keeps it bounded.
  g artifacts repositories describe dma-cache --location="$R" >/dev/null 2>&1 ||
    g artifacts repositories create dma-cache --repository-format=docker --location="$R" \
      --description="sudo.date image build cache (Bible 13:6:5a)"
  g artifacts repositories describe dockerhub --location="$R" >/dev/null 2>&1 ||
    g artifacts repositories create dockerhub --repository-format=docker --location="$R" \
      --mode=remote-repository --remote-docker-repo=DOCKER-HUB \
      --description="Docker Hub pull-through cache for base images (Bible 13:6:8a)"
fi

BUILD_PID=
if [ -z "${DMA_SKIP_BUILD:-}" ]; then
  # 13:6:12: the service image here (or in Cloud Build when this machine cannot), dma-film and dma-worker reused when
  # their inputs are unchanged; each image's digest lands in $TMP/images/<image>.ref when it is pushed.
  step "images $TAG: building in the background (deploy/build.sh)"
  DMA_REPO=$REPO DMA_CACHE_REPO=$CACHE DMA_MIRROR=$MIRROR deploy/build.sh --tag "$TAG" --out "$TMP/images" \
    </dev/null >"$TMP/build.log" 2>&1 &
  BUILD_PID=$!
fi

# 13:13:10i, 13:13:10n: the pre-deploy sign-up check, on the very service image this deploy ships (by digest), before
# anything else is changed; a failure stops the deploy, a slow run only warns (13:13:10j).
if [ "$SIGNUP_E2E" = 1 ]; then
  step "sign-up harness: waiting for the service image"
  if [ -n "$BUILD_PID" ]; then
    while [ ! -s "$TMP/images/dma-server.ref" ] && kill -0 "$BUILD_PID" 2>/dev/null; do sleep 1; done
    if [ ! -s "$TMP/images/dma-server.ref" ]; then
      wait "$BUILD_PID" || true
      cat "$TMP/build.log" >&2; echo "the service image was not built; nothing deployed" >&2; exit 1
    fi
    SERVER_REF=$(cat "$TMP/images/dma-server.ref")
  else
    SERVER_REF=$REPO/dma-server@$(g artifacts docker images describe "$REPO/dma-server:$TAG" --format='value(image_summary.digest)')
  fi
  step "sign-up harness on $SERVER_REF"
  if ! deploy/signup-e2e.sh --pre-deploy --image "$SERVER_REF" ${SIGNUP_LOCAL_ARGS[@]+"${SIGNUP_LOCAL_ARGS[@]}"}; then
    [ -n "$BUILD_PID" ] && kill "$BUILD_PID" 2>/dev/null
    echo "the sign-up harness failed: not deploying (Bible 13:13:10i)" >&2; exit 1
  fi
fi

step "APIs"
enable_apis

step "registry policies and live tags"
g artifacts repositories set-cleanup-policies dma-cache --location="$R" --policy=deploy/cache-cleanup.json \
  --no-dry-run >/dev/null
# 13:6:6a: keep the last 4 builds of each image, and always the ones in service (tagged `live`). Tag what is running
# now before the policy is applied, so a first run or a rollback made by hand is protected too.
tag_live_server() {
  local rev digest
  if rev=$(g run services describe dma-server --region="$R" --format=json 2>/dev/null |
      python3 -c 'import json,sys; t=json.load(sys.stdin)["status"]["traffic"]; print(max(t, key=lambda x: x.get("percent", 0))["revisionName"])'); then
    digest=$(g run revisions describe "$rev" --region="$R" --format='value(status.imageDigest)')
    [ -n "$digest" ] && g artifacts docker tags add "$digest" "$REPO/dma-server:live" >/dev/null
  fi
  return 0
}
tag_live_job() {  # job (13:14:7j: dma-film too)
  local img digest
  if img=$(g run jobs describe "$1" --region="$R" \
      --format='value(spec.template.spec.template.spec.containers[0].image)' 2>/dev/null) && [ -n "$img" ]; then
    digest=$(g artifacts docker images describe "$img" --format='value(image_summary.fully_qualified_digest)')
    [ -n "$digest" ] && g artifacts docker tags add "$digest" "$REPO/$1:live" >/dev/null
  fi
  return 0
}
tag_live_worker() {
  tag_live_job dma-worker
  tag_live_job dma-film
}
tag_live() {
  tag_live_server >"$TMP/tag-server.log" 2>&1 & local a=$!
  tag_live_worker >"$TMP/tag-worker.log" 2>&1 & local b=$!
  wait_all "$a:$TMP/tag-server.log" "$b:$TMP/tag-worker.log"
}
tag_live
g artifacts repositories set-cleanup-policies dma --location="$R" --policy=deploy/image-cleanup.json \
  --no-dry-run >/dev/null

step "bucket, service accounts"
g storage buckets describe "gs://$BUCKET" >/dev/null 2>&1 ||
  g storage buckets create "gs://$BUCKET" --location="$R" --uniform-bucket-level-access --public-access-prevention
for sa in dma-server dma-worker dma-scheduler dma-film dma-film-vm; do
  g iam service-accounts describe "$sa@$P.iam.gserviceaccount.com" >/dev/null 2>&1 ||
    g iam service-accounts create "$sa" --display-name="sudo.date $sa"
done
for sa in "$SA_SERVER" "$SA_WORKER"; do
  g storage buckets add-iam-policy-binding "gs://$BUCKET" --member="serviceAccount:$sa" --role=roles/storage.objectAdmin >/dev/null
done

step "Firestore (12:1:2a): (default), Native, Standard, $R, delete protection, no PITR"
if ! g firestore databases describe --database='(default)' >/dev/null 2>&1; then
  g firestore databases create --database='(default)' --location="$R" --type=firestore-native --edition=standard \
    --delete-protection >/dev/null
fi
TYPE=$(g firestore databases describe --database='(default)' --format='value(type)')
[ "$TYPE" = FIRESTORE_NATIVE ] || { echo "the (default) database is $TYPE, not Firestore Native; stopping" >&2; exit 1; }
# Only the server reaches the database; the workers go through its HTTP API. This binding is slow (about 12 s), so it
# runs beside the index changes below.
# The project's policy is changed by one job at a time, so its bindings never race: the film VMs' ones follow.
film_vm_roles() {  # 13:14:7m: the server makes and deletes film VMs; a film VM deletes itself. Only dma-film-* VMs.
  local only=$TMP/film-vms-only.json verb
  cat >"$only" <<'JSON'
{"title": "dma-film VMs only",
 "expression": "resource.type != \"compute.googleapis.com/Instance\" || resource.name.extract(\"/instances/{name}\").startsWith(\"dma-film-\")"}
JSON
  verb=create; g iam roles describe dmaFilmDispatcher --project="$P" >/dev/null 2>&1 && verb=update
  g iam roles "$verb" dmaFilmDispatcher --project="$P" --title="sudo.date film VM dispatcher" --stage=GA \
    --permissions=compute.instances.create,compute.instances.delete,compute.instances.get,compute.instances.list,compute.instances.setMetadata,compute.instances.setLabels,compute.instances.setTags,compute.instances.setServiceAccount,compute.disks.create,compute.subnetworks.use,compute.subnetworks.useExternalIp,compute.zoneOperations.get >/dev/null
  verb=create; g iam roles describe dmaFilmSelfDelete --project="$P" >/dev/null 2>&1 && verb=update
  g iam roles "$verb" dmaFilmSelfDelete --project="$P" --title="sudo.date film VM deletes itself" --stage=GA \
    --permissions=compute.instances.delete >/dev/null
  g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA_SERVER" \
    --role="projects/$P/roles/dmaFilmDispatcher" --condition-from-file="$only" >/dev/null
  g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA_FILM_VM" \
    --role="projects/$P/roles/dmaFilmSelfDelete" --condition-from-file="$only" >/dev/null
  g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA_FILM_VM" --role=roles/logging.logWriter \
    --condition=None >/dev/null
  g iam service-accounts add-iam-policy-binding "$SA_FILM_VM" --member="serviceAccount:$SA_SERVER" \
    --role=roles/iam.serviceAccountUser >/dev/null
  g artifacts repositories add-iam-policy-binding dma --location="$R" --member="serviceAccount:$SA_FILM_VM" \
    --role=roles/artifactregistry.reader >/dev/null
  # No way in: every inbound packet to a film VM is dropped, ahead of the default network's allow rules.
  g compute firewall-rules describe dma-film-deny-ingress >/dev/null 2>&1 ||
    g compute firewall-rules create dma-film-deny-ingress --network=default --direction=INGRESS --action=DENY \
      --rules=all --source-ranges=0.0.0.0/0 --target-tags=dma-film --priority=100 >/dev/null
}
project_roles() {
  g projects add-iam-policy-binding "$P" --member="serviceAccount:$SA_SERVER" --role=roles/datastore.user --condition=None \
    >/dev/null
  film_vm_roles
}
project_roles >"$TMP/datastore.log" 2>&1 &
DATASTORE_PID=$!

step "Firestore indexes, exemptions and TTL (12:1:2c, 12:1:3c) from deploy/firestore.indexes.json"
# The file is generated from crates/dma-server/src/store/schema.rs. Each change is started without waiting; one
# that exists already is fine, so every deploy can apply the whole file. Eight are started at a time (13:6:7a).
apply() {
  local out
  if ! out=$(g "$@" --async 2>&1); then
    grep -qiE 'ALREADY_EXISTS|already exists' <<<"$out" || { echo "$out" >&2; return 1; }
  fi
}
PIDS=() N=0
while IFS=$'\t' read -r -a f; do
  N=$((N + 1))
  case ${f[0]} in
    composite) apply firestore indexes composite create --database='(default)' --collection-group="${f[1]}" \
      --query-scope=collection "${f[@]:2}" >"$TMP/idx$N.log" 2>&1 & ;;
    exempt) apply firestore indexes fields update "${f[2]}" --database='(default)' --collection-group="${f[1]}" \
      --disable-indexes >"$TMP/idx$N.log" 2>&1 & ;;
    ttl) apply firestore fields ttls update "${f[2]}" --database='(default)' --collection-group="${f[1]}" --enable-ttl \
      >"$TMP/idx$N.log" 2>&1 & ;;
  esac
  PIDS+=("$!:$TMP/idx$N.log")
  if [ ${#PIDS[@]} -ge 8 ]; then wait_all "${PIDS[@]}"; PIDS=(); fi
done < <(python3 - deploy/firestore.indexes.json <<'PY'
import json, sys
d = json.load(open(sys.argv[1]))
for i in d["indexes"]:
    cfg = []
    for f in i["fields"]:
        kind = "array-config=contains" if f.get("arrayConfig") else "order=" + f["order"].lower()
        cfg.append(f"--field-config=field-path={f['fieldPath']},{kind}")
    print("\t".join(["composite", i["collectionGroup"], *cfg]))
for o in d["fieldOverrides"]:
    if o.get("indexes") == []:
        print("\t".join(["exempt", o["collectionGroup"], o["fieldPath"]]))
    if o.get("ttl"):
        print("\t".join(["ttl", o["collectionGroup"], o["fieldPath"]]))
PY
)
[ ${#PIDS[@]} -gt 0 ] && wait_all "${PIDS[@]}"
wait_all "$DATASTORE_PID:$TMP/datastore.log"

# --- secrets: find the ones the operator added by name; generate ours once. The list is read once.
step "secrets"
SECRETS=$(g secrets list --format='value(name)' | sed 's#.*/##')
find_secret() { grep -iE "$1" <<<"$SECRETS" | head -1; }
has_secret() { grep -qx "$1" <<<"$SECRETS"; }
STRIPE=$(find_secret '^stripe.*(secret|api).*key|^stripe-key|^stripe$' || true)
RESEND=$(find_secret 'resend' || true)
TYPESAFE=$(find_secret 'typesafe|jev' || true)
# 13:19:2b: Stripe and Resend are optional; moderation is not, unless opted out of by name (13:19:5a).
[ -n "$STRIPE" ] || echo "no Stripe key secret: payments and paid extras are off (13:19:2b)"
[ -n "$RESEND" ] || echo "no Resend key secret: email sign-in, invites and email alerts are off (13:19:2b)"
UNMODERATED=
if [ -z "$TYPESAFE" ]; then
  if [ "${DMA_ALLOW_UNMODERATED:-}" = 1 ]; then
    UNMODERATED=1
    echo "WARNING: no TypeSafe key secret and DMA_ALLOW_UNMODERATED=1: date lines and messages will NOT be moderated, and uploads are off (13:19:5a)"
  else
    echo "no TypeSafe key secret found: a public server needs it to moderate date lines, messages and uploads (13:19:5)." >&2
    echo "Store one (gcloud secrets create typesafe-api-key), or deploy with DMA_ALLOW_UNMODERATED=1 to run unmoderated." >&2
    exit 1
  fi
fi
put_new() {  # name, generator command; creates the secret only if missing
  has_secret "$1" && return
  g secrets create "$1" --replication-policy=automatic >/dev/null
  eval "$2" | g secrets versions add "$1" --data-file=- >/dev/null
}
reveal() { g secrets versions access latest --secret="$1"; }
put_new dma-encryption-key 'openssl rand -hex 32 | tr -d "\n"'
put_new dma-worker-token 'openssl rand -hex 32 | tr -d "\n"'
# 13:11:7a: the key of the banned-email hash; never rotated, or every ban stops matching.
put_new dma-ban-hash-key 'openssl rand -hex 32 | tr -d "\n"'
put_new dma-invite-codes 'printf "%s,%s,%s" $(openssl rand -hex 5) $(openssl rand -hex 5) $(openssl rand -hex 5)'
# 13:6:3e, 13:7:9c: the reusable test invite and the operator's token for the test outbox and purge.
put_new dma-test-invite 'printf "test-%s" $(openssl rand -hex 16)'
put_new dma-ops-token 'openssl rand -hex 32 | tr -d "\n"'

SECRETS_SERVER=(dma-encryption-key dma-worker-token dma-invite-codes dma-ban-hash-key dma-test-invite dma-ops-token)
for s in "$STRIPE" "$RESEND" "$TYPESAFE"; do
  if [ -n "$s" ]; then SECRETS_SERVER+=("$s"); fi
done
# 13:14:10u: the server hands the fal.ai key to ticketed kit workers with their claim, so it reads that secret too.
has_secret fal-api-key && SECRETS_SERVER+=(fal-api-key)
SECRETS_WORKER=(dma-worker-token fal-api-key)  # 13:14:10n: no ElevenLabs; the kit step speaks nothing
# 13:13:10h: the production sign-up smoke runs in Cloud Build, whose service account (the project's default compute
# account) reads the test invite and the operator token there.
SECRETS_BUILD=(dma-test-invite dma-ops-token)
SA_BUILD=$(g projects describe "$P" --format='value(projectNumber)')-compute@developer.gserviceaccount.com
# 13:8:7a: optional, the server's match interpreter (OpenAI); without it matching uses the algorithm of 13:8:6a.
OPENAI=; has_secret openai-api-key && OPENAI=1 && SECRETS_SERVER+=(openai-api-key)
# 13:9:6a: voice search, premium voices and cloning need a key with voices_read, voices_write and user_read,
# stored by the human as eleven-labs-voices-key; without it those tools answer 503 and starters still work.
VOICES=; has_secret eleven-labs-voices-key && VOICES=1 && SECRETS_SERVER+=(eleven-labs-voices-key)
# 13:12:2a: phone sign-up needs the Twilio Standard API key (never the account's auth token, twilio-auth-key).
TWILIO=; has_secret twilio-api-key-sid && has_secret twilio-api-secret-key && TWILIO=1 &&
  SECRETS_SERVER+=(twilio-api-key-sid twilio-api-secret-key)
# 13:16:2b, 13:16:3b: the auth token for webhook signatures only (no Messaging, so no account SID).
[ -n "$TWILIO" ] && has_secret twilio-auth-key && SECRETS_SERVER+=(twilio-auth-key)
# 13:7:8a: optional Google and Facebook sign-in, each on only when both of its secrets exist (made by the human).
GOOGLE_SSO=; has_secret google-oauth-client-id && has_secret google-oauth-client-secret && GOOGLE_SSO=1 &&
  SECRETS_SERVER+=(google-oauth-client-id google-oauth-client-secret)
FACEBOOK_SSO=; has_secret facebook-app-id && has_secret facebook-app-secret && FACEBOOK_SSO=1 &&
  SECRETS_SERVER+=(facebook-app-id facebook-app-secret)
# 13:14:7q: Modal's GPUs, when the human has stored the workspace's API token; the server starts Modal workers with it
# and hands them the ElevenLabs key with their ticketed claim (13:14:7h), so it reads that secret too.
MODAL=; has_secret modal-token-id && has_secret modal-token-secret && MODAL=1 &&
  SECRETS_SERVER+=(modal-token-id modal-token-secret eleven-labs-api-key)
# One background job per secret, so two bindings never race on the same secret's policy.
bind_secret() {  # secret, service account...
  local s=$1 sa; shift
  for sa in "$@"; do
    g secrets add-iam-policy-binding "$s" --member="serviceAccount:$sa" --role=roles/secretmanager.secretAccessor >/dev/null
  done
}
# A loop, not `printf | grep -q`: under pipefail grep's early exit can break the pipe and read as "not in the list".
in_list() {  # word, list...
  local w=$1 x; shift
  for x in "$@"; do [ "$x" = "$w" ] && return 0; done
  return 1
}
PIDS=() N=0
for s in $(printf '%s\n' "${SECRETS_SERVER[@]}" "${SECRETS_WORKER[@]}" | sort -u); do
  members=()
  in_list "$s" "${SECRETS_SERVER[@]}" && members+=("$SA_SERVER")
  in_list "$s" "${SECRETS_WORKER[@]}" && members+=("$SA_WORKER")
  in_list "$s" "${SECRETS_BUILD[@]}" && members+=("$SA_BUILD")
  N=$((N + 1))
  bind_secret "$s" "${members[@]}" >"$TMP/sec$N.log" 2>&1 &
  PIDS+=("$!:$TMP/sec$N.log")
done
wait_all "${PIDS[@]}"

# --- 13:12:2b: the one Verify Service, made once and found by name on every later run. The key reaches curl as a
# config on its standard input, so it is never an argument (visible to other processes) or printed.
VERIFY_SID=
twilio() {  # method, url, [form fields...]
  local m=$1 u=$2; shift 2
  { printf 'user = "%s:%s"\n' "$(reveal twilio-api-key-sid)" "$(reveal twilio-api-secret-key)"; } |
    curl -fsS -K - -X "$m" "$u" "$@"
}
if [ -n "$TWILIO" ]; then
  step "Twilio Verify service"
  VERIFY_SID=$(twilio GET 'https://verify.twilio.com/v2/Services?PageSize=100' |
    python3 -c 'import json,sys; s=[x["sid"] for x in json.load(sys.stdin)["services"] if x["friendly_name"]=="sudo date"]; print(s[0] if s else "")')
  if [ -z "$VERIFY_SID" ]; then
    VERIFY_SID=$(twilio POST https://verify.twilio.com/v2/Services --data-urlencode "FriendlyName=sudo date" \
      -d CodeLength=6 | python3 -c 'import json,sys; print(json.load(sys.stdin)["sid"])')
    echo "created Verify service $VERIFY_SID"
  fi
  case $VERIFY_SID in VA*) ;; *) echo "no Twilio Verify service id; stopping" >&2; exit 1 ;; esac
else
  echo "no twilio-api-key-sid and twilio-api-secret-key secrets: phone sign-up stays off (13:12:2a)"
fi

# --- 13:6:1c: people and agents use the fixed public origin; machine-to-machine calls (worker, sweep, Stripe
# webhook, health check) use the service's own run.app URL in RUN_URL, which stays the same across revisions.
step "schedules"
RUN_URL=$(g run services describe dma-server --region="$R" --format='value(status.url)' 2>/dev/null || true)
JOB_EXISTS=; g run jobs describe dma-worker --region="$R" >/dev/null 2>&1 && JOB_EXISTS=1
sched() {  # name, schedule, uri, header ("" for none), extra flags...
  local n=$1 s=$2 u=$3 h=$4; shift 4
  if g scheduler jobs describe "$n" --location="$R" >/dev/null 2>&1; then
    g scheduler jobs update http "$n" --location="$R" --schedule="$s" --uri="$u" ${h:+"--update-headers=$h"} "$@" >/dev/null
  else
    g scheduler jobs create http "$n" --location="$R" --schedule="$s" --uri="$u" ${h:+"--headers=$h"} "$@" >/dev/null
  fi
}
schedules() {
  if g scheduler jobs describe dma-worker-run --location="$R" >/dev/null 2>&1; then
    g scheduler jobs delete dma-worker-run --location="$R" --quiet >/dev/null
  fi
  sched dma-sweep "* * * * *" "$RUN_URL/api/v1/worker/sweep" "Authorization=Bearer $(reveal dma-worker-token)" \
    --http-method=POST
  # 13:6:7d: its own schedule, so it still runs when dma-sweep does not.
  sched dma-sweep-watch "*/10 * * * *" "$RUN_URL/api/v1/worker/sweep-watch" "Authorization=Bearer $(reveal dma-worker-token)" \
    --http-method=POST
}
# 13:6:1a: the server's sweep starts the job when work waits; there is no fixed schedule.
job_invoker() {
  g run jobs add-iam-policy-binding dma-worker --region="$R" --member="serviceAccount:$SA_SERVER" --role=roles/run.invoker >/dev/null
}
# 13:14:7i, 13:14:7j: the server starts the film job with its ticket and kind as environment overrides, which
# needs run.jobs.runWithOverrides; the run invoker alone is refused with 403.
FILM_EXISTS=; g run jobs describe dma-film --region="$R" >/dev/null 2>&1 && FILM_EXISTS=1
film_invoker() {
  g run jobs add-iam-policy-binding dma-film --region="$R" --member="serviceAccount:$SA_SERVER" \
    --role=roles/run.jobsExecutorWithOverrides >/dev/null
}
[ -n "$FILM_EXISTS" ] && film_invoker
SCHEDULED=; [ -n "$RUN_URL" ] && schedules && SCHEDULED=1
[ -n "$JOB_EXISTS" ] && job_invoker

# Implements 13:6:1d: sudo.date is verified in Resend; the stored key may only send.
# 13:6:3a, 13:6:11b: sign-up is open, with the daily cap on free spending.
# 13:19:4a: without DMA_EMAIL_FROM, the sender is on the public origin's host.
ORIGIN_HOST=${DMA_PUBLIC_ORIGIN#https://}; ORIGIN_HOST=${ORIGIN_HOST%%/*}; ORIGIN_HOST=${ORIGIN_HOST%%:*}
FROM=${DMA_EMAIL_FROM:-"sudo.date <dates@$ORIGIN_HOST>"}
# 13:14:10n: the film renderer is the only renderer since milestone 9; DMA_WORKER_JOB starts the kit worker only.
ENV="DMA_FIRESTORE_PROJECT=$P,DMA_GCS_BUCKET=$BUCKET,DMA_WORKER_JOB=projects/$P/locations/$R/jobs/dma-worker,DMA_COMP_EMAILS=${DMA_COMP_EMAILS:-},DMA_FILM_JOB=projects/$P/locations/$R/jobs/dma-film,DMA_PRICE_VOICED_DATE_CENTS=299,DMA_PRICE_CHARACTER_DESIGN_CENTS=999,DMA_PRICE_PREMIUM_VOICE_CENTS=499,DMA_PRICE_VOICE_CLONE_CENTS=499,DMA_PRICE_LONG_VIDEO_MINUTE_CENTS=50,DMA_PRICE_VOICED_EXTRA_MINUTE_CENTS=100,DMA_PRICE_LIVE_STREAM_CENTS=100,DMA_CREDIT_PACKS=1000:1000/2000:2100/5000:5300,DMA_ALERT_EMAIL=${DMA_ALERT_EMAIL:-},DMA_ADMIN_HUMAN_IDS=${DMA_ADMIN_HUMAN_IDS:-},DMA_HOUSE_HUMAN_IDS=${DMA_HOUSE_HUMAN_IDS:-},DMA_PERSONAL_AGENTS=${DMA_PERSONAL_AGENTS:-},DMA_OPEN_SIGNUP=1,DMA_FREE_SPEND_DAILY_CAP_USD=${DMA_FREE_SPEND_DAILY_CAP_USD:-25},DMA_KIT_CAP_USD=${DMA_KIT_CAP_USD:-30},RUST_LOG=info"
SEC="DMA_ENCRYPTION_KEY_HEX=dma-encryption-key:latest,DMA_WORKER_TOKEN=dma-worker-token:latest"
SEC+=",DMA_INVITE_CODES=dma-invite-codes:latest,DMA_BAN_HASH_KEY_HEX=dma-ban-hash-key:latest"
[ -n "$STRIPE" ] && SEC+=",STRIPE_SECRET_KEY=$STRIPE:latest"
[ -n "$RESEND" ] && SEC+=",RESEND_API_KEY=$RESEND:latest"
[ -n "$TYPESAFE" ] && SEC+=",TYPESAFE_API_KEY=$TYPESAFE:latest"
[ -n "$UNMODERATED" ] && ENV+=",DMA_ALLOW_UNMODERATED=1"
SEC+=",DMA_TEST_INVITE=dma-test-invite:latest,DMA_OPS_TOKEN=dma-ops-token:latest"
has_secret dma-stripe-webhook-secret && SEC+=",STRIPE_WEBHOOK_SECRET=dma-stripe-webhook-secret:latest"
[ -n "$VOICES" ] && SEC+=",ELEVENLABS_VOICES_API_KEY=eleven-labs-voices-key:latest"
[ -n "$OPENAI" ] && SEC+=",OPENAI_API_KEY=openai-api-key:latest"
if [ -n "$TWILIO" ]; then
  SEC+=",TWILIO_API_KEY_SID=twilio-api-key-sid:latest,TWILIO_API_KEY_SECRET=twilio-api-secret-key:latest"
  ENV+=",DMA_TWILIO_VERIFY_SERVICE_SID=$VERIFY_SID"
fi
# 13:16:3b: no quiet-agent texts: the Messaging Service and its toll-free verification are never looked up, so an
# approved verification turns nothing on. The auth token, when stored, only checks Twilio's webhook signatures, so a
# STOP to the number is still recorded (13:16:2b).
[ -n "$TWILIO" ] && has_secret twilio-auth-key && SEC+=",TWILIO_AUTH_TOKEN=twilio-auth-key:latest"
# 13:14:7g, 13:14:7n, 13:14:7q: film workers start through a chain, `+` between links (a comma would split
# --set-env-vars): Modal's GPUs (when its token is stored), Cloud Run's L4 (named only once its job exists: see the
# film GPU job step below), a c4a VM on Compute Engine, then the Cloud Run CPU job; a whole date tries Modal, then the
# CPU links. A VM or a Modal worker needs the service's own address, so the first deploy of all (no RUN_URL yet) uses
# Cloud Run only. DMA_FILM_DISPATCH itself is added to ENV after that step.
FILM_DISPATCH_DEFAULT=gce+cloud-run
[ -n "$MODAL" ] && FILM_DISPATCH_DEFAULT=modal+cloud-run-gpu+gce+cloud-run
FILM_DISPATCH=${DMA_FILM_DISPATCH:-$FILM_DISPATCH_DEFAULT}
FILM_DISPATCH=${FILM_DISPATCH//,/+}
[ -n "$RUN_URL" ] || FILM_DISPATCH=cloud-run
if [[ $FILM_DISPATCH == *gce* ]]; then
  ENV+=",DMA_FILM_SERVER_URL=$RUN_URL,DMA_FILM_IMAGE=$REPO/dma-film:$TAG,DMA_FILM_GCE_SERVICE_ACCOUNT=$SA_FILM_VM"
  ENV+=",DMA_FILM_GCE_PROJECT=$P,DMA_FILM_GCE_MACHINE=${DMA_FILM_GCE_MACHINE:-c4a-highcpu-16}"
  ENV+=",DMA_FILM_GCE_ZONES=${DMA_FILM_GCE_ZONES:-$R-a $R-b $R-c $R-f}"
  ENV+=",DMA_FILM_ELEVENLABS_SECRET=projects/$P/secrets/eleven-labs-api-key/versions/latest"
fi
if [[ $FILM_DISPATCH == *modal* ]]; then
  [ -n "$MODAL" ] || { echo "DMA_FILM_DISPATCH names modal but no modal-token-id and modal-token-secret secrets" >&2; exit 1; }
  config_need DMA_FILM_MODAL_URL  # 13:19:2a: the URL `modal deploy deploy/modal/film.py` prints
  ENV+=",DMA_FILM_MODAL_URL=$DMA_FILM_MODAL_URL"
  [[ $FILM_DISPATCH == *gce* ]] || ENV+=",DMA_FILM_SERVER_URL=$RUN_URL"
  SEC+=",DMA_MODAL_TOKEN_ID=modal-token-id:latest,DMA_MODAL_TOKEN_SECRET=modal-token-secret:latest"
  SEC+=",DMA_FILM_VOICE_KEY=eleven-labs-api-key:latest"
fi
if [ -n "$GOOGLE_SSO" ]; then
  SEC+=",GOOGLE_OAUTH_CLIENT_ID=google-oauth-client-id:latest,GOOGLE_OAUTH_CLIENT_SECRET=google-oauth-client-secret:latest"
else
  echo "no google-oauth-client-id and google-oauth-client-secret secrets: Google sign-in stays off (13:7:8a)"
fi
if [ -n "$FACEBOOK_SSO" ]; then
  SEC+=",FACEBOOK_APP_ID=facebook-app-id:latest,FACEBOOK_APP_SECRET=facebook-app-secret:latest"
else
  echo "no facebook-app-id and facebook-app-secret secrets: Facebook sign-in stays off (13:7:8a)"
fi
PUBLIC_ORIGIN=$DMA_PUBLIC_ORIGIN
WSEC="DMA_WORKER_TOKEN=dma-worker-token:latest,DMA_SECRET_FAL_API_KEY=fal-api-key:latest"

if [ -n "$BUILD_PID" ]; then
  step "waiting for the images"
  if ! wait "$BUILD_PID"; then cat "$TMP/build.log" >&2; echo "the image build failed; nothing deployed" >&2; exit 1; fi
  cat "$TMP/build.log"
fi

# 13:14:10s, 13:14:10u: the Rust kit worker, `dma-film kit work` on the film image with the kit worker's account, size and
# secrets, made before the service so the service names it only when it exists. New kit jobs are its by default
# (DMA_KIT_BUILDER=python at a deploy hands them back); any of its tries that fails but for a rejection goes back to
# the Python worker.
KVERB=create; g run jobs describe dma-kit --region="$R" >/dev/null 2>&1 && KVERB=update
if g run jobs "$KVERB" dma-kit --image="$REPO/dma-film:$TAG" --region="$R" --service-account="$SA_WORKER" \
  --command=dma-film --args=kit,work,--drain,--root,/tmp/kits \
  --cpu=2 --memory=4Gi --task-timeout=3600 --max-retries=0 \
  --set-env-vars="DMA_SERVER_URL=$RUN_URL,DMA_GCS_BUCKET=$BUCKET,DMA_LEDGER_BUCKET=$BUCKET,DMA_KIT_CAP_USD=${DMA_KIT_CAP_USD:-30}" \
  --set-secrets="$WSEC" >"$TMP/kitjob.log" 2>&1; then
  g run jobs add-iam-policy-binding dma-kit --region="$R" --member="serviceAccount:$SA_SERVER" --role=roles/run.invoker >/dev/null
  ENV+=",DMA_KIT_RUST_JOB=projects/$P/locations/$R/jobs/dma-kit,DMA_KIT_BUILDER=${DMA_KIT_BUILDER:-rust}"
  # 13:14:10u: one worker per kit, on Modal first (when its token is stored and the service has an address its
  # workers can call), then on this job with the kit's ticket; the server hands them the fal.ai key with the claim.
  KIT_DISPATCH_DEFAULT=cloud-run
  [ -n "$MODAL" ] && [ -n "$RUN_URL" ] && KIT_DISPATCH_DEFAULT=modal+cloud-run
  KIT_DISPATCH=${DMA_KIT_DISPATCH:-$KIT_DISPATCH_DEFAULT}
  KIT_DISPATCH=${KIT_DISPATCH//,/+}
  ENV+=",DMA_KIT_DISPATCH=$KIT_DISPATCH"
  SEC+=",DMA_SECRET_FAL_API_KEY=fal-api-key:latest"
  if [[ $KIT_DISPATCH == *modal* ]]; then
    [ -n "$MODAL" ] || { echo "DMA_KIT_DISPATCH names modal but no modal-token-id and modal-token-secret secrets" >&2; exit 1; }
    config_need DMA_KIT_MODAL_URL  # 13:19:2a: the URL `modal deploy deploy/modal/kit.py` prints
    ENV+=",DMA_KIT_MODAL_URL=$DMA_KIT_MODAL_URL"
    [[ $ENV == *DMA_FILM_SERVER_URL=* ]] || ENV+=",DMA_FILM_SERVER_URL=$RUN_URL"
    [[ $SEC == *DMA_MODAL_TOKEN_ID=* ]] || SEC+=",DMA_MODAL_TOKEN_ID=modal-token-id:latest,DMA_MODAL_TOKEN_SECRET=modal-token-secret:latest"
  fi
else
  echo "dma-kit not $KVERB""d: kits stay the Python worker's ($(tail -1 "$TMP/kitjob.log"))"
fi

# 13:14:7q: the same image with one L4, for `cloud-run-gpu`, made before the service so the service names the link
# only when the job exists. Without L4 quota creating it is refused: say so, and leave `cloud-run-gpu` and
# DMA_FILM_GPU_JOB out of the service (--set-env-vars replaces them); the first deploy after the quota arrives puts
# them back.
# 13:14:7q: on Cloud Run's L4 the image names its own Vulkan ICD and EGL vendor files (deploy/film.Dockerfile).
CLOUD_RUN_VULKAN="VK_DRIVER_FILES=/opt/dma-film/nvidia_icd.json,__EGL_VENDOR_LIBRARY_FILENAMES=/opt/dma-film/10_nvidia_egl.json"
if [[ $FILM_DISPATCH == *cloud-run-gpu* ]]; then
  step "film GPU job (13:14:7q)"
  GVERB=create; g run jobs describe dma-film-gpu --region="$R" >/dev/null 2>&1 && GVERB=update
  bind_secret eleven-labs-api-key "$SA_FILM"
  # A GPU job whose task may run past an hour is a Cloud Run beta feature: `gcloud run` (GA) refuses it, `gcloud beta`
  # marks the job BETA (run.googleapis.com/launch-stage), which the API then accepts.
  g beta run jobs "$GVERB" dma-film-gpu --image="$REPO/dma-film:$TAG" --region="$R" --service-account="$SA_FILM" \
    --cpu=8 --memory=16Gi --gpu=1 --gpu-type=nvidia-l4 --no-gpu-zonal-redundancy --task-timeout=14400 \
    --max-retries=0 --set-env-vars="DMA_SERVER_URL=$RUN_URL,DMA_FILM_BACKEND=gpu,$CLOUD_RUN_VULKAN" \
    --set-secrets="ELEVENLABS_API_KEY=eleven-labs-api-key:latest" >"$TMP/gpujob.log" 2>&1 ||
    echo "dma-film-gpu not $GVERB""d (no Cloud Run L4 quota?): $(tail -1 "$TMP/gpujob.log")"
  if g run jobs describe dma-film-gpu --region="$R" >/dev/null 2>&1; then
    g run jobs add-iam-policy-binding dma-film-gpu --region="$R" --member="serviceAccount:$SA_SERVER" \
      --role=roles/run.jobsExecutorWithOverrides >/dev/null
    ENV+=",DMA_FILM_GPU_JOB=projects/$P/locations/$R/jobs/dma-film-gpu"
  else
    FILM_DISPATCH=$(tr + '\n' <<<"$FILM_DISPATCH" | { grep -vx cloud-run-gpu || true; } | paste -sd+ -)
    FILM_DISPATCH=${FILM_DISPATCH:-cloud-run}
    echo "dma-film-gpu does not exist: cloud-run-gpu left out of DMA_FILM_DISPATCH ($FILM_DISPATCH)"
  fi
fi
ENV+=",DMA_FILM_DISPATCH=$FILM_DISPATCH"

step "service"
# 13:6:6a: the images going into service are tagged `live` while the service deploys; the first steps of every run
# re-tag whatever is actually serving, so a deploy that fails after this is corrected by the next one.
{ g artifacts docker tags add "$REPO/dma-server:$TAG" "$REPO/dma-server:live" >/dev/null &&
  g artifacts docker tags add "$REPO/dma-worker:$TAG" "$REPO/dma-worker:live" >/dev/null &&
  g artifacts docker tags add "$REPO/dma-film:$TAG" "$REPO/dma-film:live" >/dev/null; } >"$TMP/tag.log" 2>&1 &
TAG_PID=$!
deploy_service() {
  local remove=""
  if g run services describe dma-server --region="$R" --format='value(spec.template.spec.containers[].name)' 2>/dev/null | tr ';' '\n' | grep -qx play; then
    remove="--remove-containers=play"
  fi
  g run deploy dma-server $remove --region="$R" --service-account="$SA_SERVER" \
    --clear-cloudsql-instances --allow-unauthenticated --min-instances=0 --max-instances=3 \
    --cpu-throttling --timeout=3600 \
    --container=dma-server --image="$REPO/dma-server:$TAG" --port=8080 --memory=1Gi --cpu=1 \
    --set-env-vars="$ENV,DMA_PUBLIC_ORIGIN=$PUBLIC_ORIGIN,DMA_EMAIL_FROM=$FROM" \
    --set-secrets="$SEC"
}
# 12:1:4b, 13:6:7d: the sweep stays paused while a new revision starts; guard_exit resumes it on every exit.
guard_sweep_pause
deploy_service
[ -n "$RUN_URL" ] || RUN_URL=$(g run services describe dma-server --region="$R" --format='value(status.url)')

if [ -n "$STRIPE" ] && ! has_secret dma-stripe-webhook-secret; then
  step "Stripe webhook"
  WHSEC=$(reveal "$STRIPE" | { read -r k; curl -fsS -u "$k:" https://api.stripe.com/v1/webhook_endpoints \
    --data-urlencode "url=$RUN_URL/api/v1/webhooks/stripe" -d "enabled_events[]=checkout.session.completed" \
    -d "enabled_events[]=checkout.session.async_payment_succeeded" -d "description=Date My Agent"; } |
    python3 -c 'import json,sys; print(json.load(sys.stdin)["secret"])')
  g secrets create dma-stripe-webhook-secret --replication-policy=automatic >/dev/null
  printf %s "$WHSEC" | g secrets versions add dma-stripe-webhook-secret --data-file=- >/dev/null
  unset WHSEC
  g secrets add-iam-policy-binding dma-stripe-webhook-secret --member="serviceAccount:$SA_SERVER" \
    --role=roles/secretmanager.secretAccessor >/dev/null
  SEC+=",STRIPE_WEBHOOK_SECRET=dma-stripe-webhook-secret:latest"
  deploy_service
fi

step "worker job"
# 13:6:1e: sized to the measured kit build (about 1.5 GiB and one busy vCPU at most), with headroom.
VERB=create; [ -n "$JOB_EXISTS" ] && VERB=update
g run jobs "$VERB" dma-worker --image="$REPO/dma-worker:$TAG" --region="$R" --service-account="$SA_WORKER" \
  --cpu=2 --memory=4Gi --task-timeout=3600 --max-retries=0 \
  --set-env-vars="DMA_SERVER_URL=$RUN_URL,DMA_GCS_BUCKET=$BUCKET,DMA_KIT_CAP_USD=${DMA_KIT_CAP_USD:-30}" \
  --set-secrets="$WSEC"

step "film job (13:14:7j)"
# Its machine: DMA_FILM_CPU and DMA_FILM_MEMORY; DMA_FILM_GPU=nvidia-l4 gives it an L4 (at least 4 vCPU, 16Gi).
FILM_ENV="DMA_SERVER_URL=$RUN_URL"
if [ -n "${DMA_FILM_GPU:-}" ]; then
  FILM_RES=(--cpu="${DMA_FILM_CPU:-8}" --memory="${DMA_FILM_MEMORY:-16Gi}")
  FILM_RES+=(--gpu=1 --gpu-type="$DMA_FILM_GPU" --no-gpu-zonal-redundancy)
  FILM_ENV+=",DMA_FILM_BACKEND=gpu,$CLOUD_RUN_VULKAN"
else
  FILM_RES=(--cpu="${DMA_FILM_CPU:-8}" --memory="${DMA_FILM_MEMORY:-8Gi}")
  [ -n "$FILM_EXISTS" ] && FILM_RES+=(--gpu=0)
fi
bind_secret eleven-labs-api-key "$SA_FILM" "$SA_FILM_VM"
FVERB=create; [ -n "$FILM_EXISTS" ] && FVERB=update
g run jobs "$FVERB" dma-film --image="$REPO/dma-film:$TAG" --region="$R" --service-account="$SA_FILM" \
  "${FILM_RES[@]}" --task-timeout=14400 --max-retries=0 \
  --set-env-vars="$FILM_ENV" --set-secrets="ELEVENLABS_API_KEY=eleven-labs-api-key:latest"
# A first deploy, before the job or service existed, finishes the steps that needed them.
[ -n "$FILM_EXISTS" ] || film_invoker

# 13:6:10b: the worker-VM sweeper runs this deploy's service image; its own account, job and schedule.
step "worker-VM sweeper (13:6:10b)"
DMA_GCP_PROJECT=$P DMA_GCP_REGION=$R DMA_GCP_ACCOUNT=${DMA_GCP_ACCOUNT:-} DMA_EMAIL_FROM=$FROM \
  deploy/vm-sweeper.sh "$REPO/dma-server:$TAG"

# 13:18:4b: the house agents' job runs this deploy's service image, once their keys exist (deploy/house.sh setup).
if g secrets describe dma-house-keys >/dev/null 2>&1; then
  step "house agents (13:18:4b)"
  DMA_GCP_PROJECT=$P DMA_GCP_REGION=$R DMA_GCP_ACCOUNT=${DMA_GCP_ACCOUNT:-} DMA_EMAIL_FROM=$FROM \
    deploy/house.sh "$REPO/dma-server:$TAG"
else
  echo "no dma-house-keys secret: house agents not set up (deploy/house.sh setup, 13:18:4a)"
fi

# 13:14:7p, 13:14:10u: the Modal apps (deploy/modal/film.py, deploy/modal/kit.py) from this checkout, with the stored
# token in modal's environment only. Needs the `modal` CLI (pip install modal); without it the apps already deployed stay.
if [[ $FILM_DISPATCH == *modal* || ${KIT_DISPATCH:-} == *modal* ]]; then
  step "modal app (13:14:7p)"
  if command -v modal >/dev/null; then
    # 13:6:8b: Modal runs the image this build pushed, pulled with a read-only key of its own.
    SA_PULL=dma-modal-pull@$P.iam.gserviceaccount.com
    g iam service-accounts describe "$SA_PULL" >/dev/null 2>&1 ||
      g iam service-accounts create dma-modal-pull --display-name="Modal pulls dma-film (Bible 13:6:8b)" >/dev/null
    g artifacts repositories add-iam-policy-binding dma --location="$R" --member="serviceAccount:$SA_PULL" \
      --role=roles/artifactregistry.reader >/dev/null
    export MODAL_TOKEN_ID MODAL_TOKEN_SECRET
    MODAL_TOKEN_ID=$(reveal modal-token-id) MODAL_TOKEN_SECRET=$(reveal modal-token-secret)
    if ! modal secret list --json 2>/dev/null | grep -q '"name": "dma-artifact-reader"'; then
      # The key goes from gcloud to Modal through a pipe: never shown, never on disk (1:3:10a).
      # (`modal secret create --from-json` cannot read a pipe, so Modal's Python client stores it.)
      g iam service-accounts keys create /dev/stdout --iam-account="$SA_PULL" 2>/dev/null | python3 -c '
import json, sys, modal
key = sys.stdin.read()
assert json.loads(key).get("private_key"), "no key from gcloud"
modal.Secret.objects.create("dma-artifact-reader", {"SERVICE_ACCOUNT_JSON": key})'
    fi
    if [[ $FILM_DISPATCH == *modal* ]]; then
      DMA_FILM_IMAGE=$REPO/dma-film:$TAG modal deploy deploy/modal/film.py >"$TMP/modal.log" 2>&1 ||
        { cat "$TMP/modal.log" >&2; exit 1; }
    fi
    if [[ ${KIT_DISPATCH:-} == *modal* ]]; then
      DMA_FILM_IMAGE=$REPO/dma-film:$TAG modal deploy deploy/modal/kit.py >>"$TMP/modal.log" 2>&1 ||
        { cat "$TMP/modal.log" >&2; exit 1; }
    fi
    unset MODAL_TOKEN_ID MODAL_TOKEN_SECRET
    grep -E 'modal.run|deployed' "$TMP/modal.log" || true
  else
    echo "no modal CLI: the Modal app was not redeployed (pip install modal)" >&2
  fi
fi
[ -n "$JOB_EXISTS" ] || job_invoker
[ -n "$SCHEDULED" ] || schedules

step "health"
HEALTH=$(curl -fsS "$RUN_URL/health")
echo "health: $HEALTH"
wait_all "$TAG_PID:$TMP/tag.log"
grep -q '"storage":"firestore"' <<<"$HEALTH" || { echo "the server is not on Firestore; stopping" >&2; exit 1; }
guard_sweep_resume
step "deployed $TAG at $RUN_URL (public origin $PUBLIC_ORIGIN, MCP: $PUBLIC_ORIGIN/mcp)"
# 13:13:10h, 13:13:10k: the production sign-up smoke with the test invite, addresses and numbers, when this deploy
# changed sign-up (or forced); it purges what it made. Since 2026-12-18 it runs on this machine, at low priority, and in
# the harness image on Cloud Build only when it cannot (13:13:10n, 13:6:12g); a failure is reported, the deploy stands.
if [ "$SIGNUP_SMOKE" = 1 ]; then
  step "production sign-up smoke"
  deploy/signup-e2e.sh --target prod ${SIGNUP_PROD_ARGS[@]+"${SIGNUP_PROD_ARGS[@]}"} ||
    echo "the production sign-up smoke failed: see the artifacts folder printed above (Bible 13:13:10h)" >&2
fi
