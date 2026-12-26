#!/bin/bash
# Implements 13:19:2, 13:19:2a, 13:19:2b — runs deploy/deploy.sh against a fake `gcloud`, `git` and `curl` and checks
# what it would do to a project, without touching one:
#   1. a fresh project with only the required secrets (a TypeSafe key; the rest deploy.sh makes) deploys, with
#      Stripe, Resend, Twilio, sign-in, OpenAI, ElevenLabs and Modal off;
#   2. the same without a TypeSafe key stops, unless DMA_ALLOW_UNMODERATED=1;
#   3. with no deploy/prod.env and no DMA_GCP_PROJECT it stops before calling gcloud, naming what to set;
#   4. with deploy/prod.env (when present) the service gets the operator's values from it.
#
#   deploy/deploy.test.sh                      # the checks
#   deploy/deploy.test.sh --trace DIR SCENARIO # print the normalised gcloud calls deploy.sh in DIR makes for a
#                                              # scenario (fresh | prod | prod-first), for comparing two versions of deploy.sh
# Needs bash, python3 and openssl; runs nothing remote.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(dirname "$HERE")

# The fake tools. FAKE is the fake project's folder: secrets (one name per line), exists (a marker for a project
# deployed before), calls (every gcloud call, one per line).
fake_tools() {  # dir
  local bin=$1/bin
  mkdir -p "$bin"
  cat >"$bin/gcloud" <<'EOF'
#!/bin/bash
args=()
for a in "$@"; do case $a in --project=*|--account=*|--quiet) ;; *) args+=("$a") ;; esac; done
set -- "${args[@]}"
echo "$*" >>"$FAKE/calls"
has() { grep -qx "$1" "$FAKE/secrets" 2>/dev/null; }
old() { [ -f "$FAKE/exists" ]; }
case "$*" in
  "secrets list"*) cat "$FAKE/secrets" 2>/dev/null ;;
  "secrets describe "*) has "$3" ;;
  "secrets create "*) echo "$3" >>"$FAKE/secrets" ;;
  "secrets versions access"*) echo fake-secret-value ;;
  "secrets versions add"*) cat >/dev/null ;;  # reads its value, as gcloud does
  "artifacts repositories list"*) old && printf 'projects/p/locations/r/repositories/%s\n' dma dma-cache dockerhub ;;
  "artifacts repositories describe"*) old ;;
  "artifacts docker images describe"*) echo sha256:0000 ;;
  "run deploy dma-server"*) touch "$FAKE/service" ;;
  "run services describe dma-server"*"value(status.url)"*)
    { old || [ -f "$FAKE/service" ]; } && echo https://dma-server-fake.a.run.app ;;
  "run services describe dma-server"*"containers[].name"*) old && echo dma-server ;;
  "run services describe dma-server"*) old && echo '{"status":{"traffic":[{"revisionName":"dma-server-1","percent":100}]}}' ;;
  "run revisions describe"*) echo sha256:0000 ;;
  "run jobs describe"*"--format="*) old && echo image@sha256:0000 ;;
  "run jobs describe dma-film-gpu"*) false ;;
  "run jobs describe "*) old ;;
  "scheduler jobs describe dma-sweep "*"value(state)"*) old && echo ENABLED ;;
  "scheduler jobs describe "*) old ;;
  "storage buckets describe"*) old ;;
  "storage cp "*) true ;;
  "storage objects describe"*) echo 1 ;;
  "storage cat "*) false ;;
  "iam service-accounts describe"*) old ;;
  "iam roles describe"*) old ;;
  "compute firewall-rules describe"*) old ;;
  "firestore databases describe"*"value(type)"*) echo FIRESTORE_NATIVE ;;
  "firestore databases describe"*) old ;;
  "projects describe"*) echo 123456 ;;
  *) true ;;
esac
EOF
  cat >"$bin/git" <<'EOF'
#!/bin/bash
case "$*" in
  "rev-parse --short=12 HEAD") echo 0123456789ab ;;
  "rev-parse "*) echo 0123456789abcdef0123456789abcdef01234567 ;;
  "status "*|"fetch "*) ;;
  *) exit 1 ;;
esac
EOF
  cat >"$bin/curl" <<'EOF'
#!/bin/bash
case " $* " in *" -K - "*) cat >/dev/null ;; esac  # reads its config, as curl does
case "$*" in
  *verify.twilio.com/v2/Services\?*) echo '{"services":[{"sid":"VA00000000000000000000000000000000","friendly_name":"sudo date"}]}' ;;
  */health) echo '{"status":"ok","storage":"firestore"}' ;;
  *api.stripe.com*) echo '{"secret":"whsec_fake"}' ;;
  *) exit 1 ;;
esac
EOF
  chmod +x "$bin"/*
}

# The production project's secrets, by name (deploy.sh finds Stripe, Resend and TypeSafe by pattern).
PROD_SECRETS="dma-encryption-key dma-worker-token dma-ban-hash-key dma-invite-codes dma-test-invite dma-ops-token
stripe-secret-key resend-api-key typesafe-api-key dma-stripe-webhook-secret fal-api-key openai-api-key
eleven-labs-voices-key eleven-labs-api-key twilio-api-key-sid twilio-api-secret-key twilio-auth-key
google-oauth-client-id google-oauth-client-secret facebook-app-id facebook-app-secret modal-token-id
modal-token-secret dma-house-keys"

# A new fake project for a scenario, in $FAKE: fresh (only a TypeSafe key), fresh-unmoderated (no secrets), prod
# (the production secrets, deployed before) or prod-first (the production secrets, never deployed).
new_fake() {  # scenario
  export FAKE
  FAKE=$(mktemp -d)
  fake_tools "$FAKE"
  : >"$FAKE/calls"
  case $1 in
    prod) tr ' ' '\n' <<<"$PROD_SECRETS" | grep . >"$FAKE/secrets"; touch "$FAKE/exists" ;;
    prod-first) tr ' ' '\n' <<<"$PROD_SECRETS" | grep . >"$FAKE/secrets" ;;
    fresh) echo typesafe-api-key >"$FAKE/secrets" ;;
    fresh-unmoderated) : >"$FAKE/secrets" ;;
  esac
}

# Runs deploy.sh from the tree DIR in a new fake project; prints its output; the calls land in $FAKE/calls.
run_deploy() {  # dir scenario [VAR=value…]
  local dir=$1; shift 2
  (cd "$dir" && env -i PATH="$FAKE/bin:/usr/bin:/bin:/usr/sbin:/sbin" HOME="$FAKE" TMPDIR="$FAKE" FAKE="$FAKE" \
    DMA_SKIP_BUILD=1 DMA_SIGNUP_E2E=0 DMA_SIGNUP_SMOKE=0 "$@" bash deploy/deploy.sh 2>&1)
}
deploy_in() {  # dir scenario [VAR=value…]: a new fake project, then the deploy; the output in $OUT
  new_fake "$2"
  OUT=$(run_deploy "$@")
}

# The calls that shape the project, with run-specific paths taken out.
normalise() {
  sed -E -e "s#$FAKE#FAKE#g" -e 's#/(tmp|var/folders)/[^ ]*#TMP#g' "$FAKE/calls" | sort
}

if [ "${1:-}" = --trace ]; then
  shift
  new_fake "$2"
  run_deploy "$1" "$2" "${@:3}" >"${TRACE_OUT:-/dev/null}"
  normalise
  rm -rf "$FAKE"
  exit 0
fi

PASS=0 FAIL=0
check() {  # name want got
  if [ "$2" = "$3" ]; then PASS=$((PASS + 1)); echo "ok   $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1: want '$2', got '$3'"; fi
}
has_call() { grep -q -- "$1" "$FAKE/calls" && echo yes || echo no; }
service_env() { grep '^run deploy dma-server' "$FAKE/calls" | tail -1 | sed -n 's/.* --set-env-vars=\(.*\) --set-secrets=.*/\1/p'; }
service_sec() { grep '^run deploy dma-server' "$FAKE/calls" | tail -1 | sed -n 's/.* --set-secrets=//p'; }

# A tree without deploy/prod.env, as the public copy is.
BARE=$(mktemp -d)
trap 'rm -rf "$BARE"' EXIT
mkdir -p "$BARE/deploy"
cp -R "$HERE"/. "$BARE/deploy/"
rm -f "$BARE/deploy/prod.env" "$BARE/deploy/signup-e2e.sh" "$BARE/deploy/signup-impact.py"

# 3. No prod.env and no project: stops before any gcloud call.
deploy_in "$BARE" fresh; out=$OUT
check "no project: stops" yes "$(grep -q 'DMA_GCP_PROJECT' <<<"$out" && grep -q 'deploy/prod.env' <<<"$out" && echo yes || echo no)"
check "no project: no gcloud call" 0 "$(wc -l <"$FAKE/calls" | tr -d ' ')"
rm -rf "$FAKE"

# 1. A fresh project with only the required values and a TypeSafe key.
# The sign-up checks are left to deploy.sh here: without the harness it must skip them by itself.
REQ=(DMA_GCP_PROJECT=selfhost-123 DMA_PUBLIC_ORIGIN=https://dates.example.org DMA_SIGNUP_E2E= DMA_SIGNUP_SMOKE=)
deploy_in "$BARE" fresh "${REQ[@]}"; out=$OUT
check "fresh: deployed" yes "$(grep -q '== .*deployed 0123456789ab' <<<"$out" && echo yes || { echo "$out" | tail -5 >&2; echo no; })"
env=$(service_env) sec=$(service_sec)
check "fresh: origin" yes "$(grep -q 'DMA_PUBLIC_ORIGIN=https://dates.example.org' <<<"$env" && echo yes || echo no)"
check "fresh: sender from the origin" yes "$(grep -q 'DMA_EMAIL_FROM=sudo.date <dates@dates.example.org>' "$FAKE/calls" && echo yes || echo no)"
check "fresh: project" yes "$(grep -q 'DMA_FIRESTORE_PROJECT=selfhost-123,' <<<"$env" && echo yes || echo no)"
check "fresh: TypeSafe bound" yes "$(grep -q 'TYPESAFE_API_KEY=typesafe-api-key:latest' <<<"$sec" && echo yes || echo no)"
check "fresh: no Stripe" no "$(grep -q 'STRIPE' <<<"$sec" && echo yes || echo no)"
check "fresh: no Resend" no "$(grep -q 'RESEND' <<<"$sec" && echo yes || echo no)"
# None of the reference deployment's own values (deploy/prod.env, when this checkout has it) reach a self-hoster.
ours=$( [ -f "$HERE/prod.env" ] && sed -n 's/^: "\${[A-Z_]*:=\(.*\)}"$/\1/p' "$HERE/prod.env" | tr ';' '\n' | grep -v '^us-central1$' )
leak=no
while IFS= read -r v; do [ -n "$v" ] && grep -qF -- "$v" "$FAKE/calls" && leak="yes: $v"; done <<<"$ours"
check "fresh: none of ours" no "$leak"
check "fresh: no sign-up harness, checks skipped" yes "$(grep -q 'has no sign-up harness' <<<"$out" && echo yes || echo no)"
check "fresh: says Stripe is off" yes "$(grep -q 'no Stripe key secret' <<<"$out" && echo yes || echo no)"
check "fresh: says Resend is off" yes "$(grep -q 'no Resend key secret' <<<"$out" && echo yes || echo no)"
check "fresh: no unmoderated opt-out" no "$(grep -q 'DMA_ALLOW_UNMODERATED' <<<"$env" && echo yes || echo no)"
rm -rf "$FAKE"

# 2. No TypeSafe key: stops; the named opt-out deploys and is passed to the service.
deploy_in "$BARE" fresh-unmoderated "${REQ[@]}"; out=$OUT
check "no TypeSafe: stops" yes "$(grep -q 'DMA_ALLOW_UNMODERATED=1' <<<"$out" && ! grep -q '^run deploy' "$FAKE/calls" && echo yes || echo no)"
rm -rf "$FAKE"
deploy_in "$BARE" fresh-unmoderated "${REQ[@]}" DMA_ALLOW_UNMODERATED=1; out=$OUT
check "opt-out: deployed" yes "$(grep -q '== .*deployed 0123456789ab' <<<"$out" && echo yes || echo no)"
check "opt-out: passed on" yes "$(grep -q 'DMA_ALLOW_UNMODERATED=1' <<<"$(service_env)" && echo yes || echo no)"
rm -rf "$FAKE"

# A Resend key needs a sender: no DMA_EMAIL_FROM set and a non-default origin is fine (derived), but no origin is not.
deploy_in "$BARE" fresh DMA_GCP_PROJECT=selfhost-123; out=$OUT
check "no origin: stops" yes "$(grep -q 'DMA_PUBLIC_ORIGIN' <<<"$out" && ! grep -q '^run deploy' "$FAKE/calls" && echo yes || echo no)"
rm -rf "$FAKE"

# 4. The operator's values come from deploy/prod.env.
if [ -f "$HERE/prod.env" ]; then
  deploy_in "$ROOT" prod; out=$OUT
  env=$(service_env)
  check "prod.env: deployed" yes "$(grep -q '== .*deployed 0123456789ab' <<<"$out" && echo yes || echo no)"
  # shellcheck disable=SC1091
  want=$( (unset DMA_GCP_PROJECT DMA_PUBLIC_ORIGIN; . "$HERE/prod.env"; echo "$DMA_GCP_PROJECT $DMA_PUBLIC_ORIGIN") )
  check "prod.env: project and origin" "$want" "$(sed -n 's/.*DMA_FIRESTORE_PROJECT=\([^,]*\),.*/\1/p' <<<"$env") $(sed -n 's/.*DMA_PUBLIC_ORIGIN=\([^,]*\),.*/\1/p' <<<"$env")"
  rm -rf "$FAKE"
else
  echo "skip prod.env checks (no deploy/prod.env)"
fi

echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
