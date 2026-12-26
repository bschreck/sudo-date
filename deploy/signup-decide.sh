#!/bin/bash
# Implements 13:13:10l, 13:13:10, 13:13:10k — whether a deploy runs the sign-up checks, decided from the diff between the commit
# the live service runs and the commit being deployed, against the one list in deploy/signup-paths.txt.
#
#   source deploy/signup-decide.sh            # deploy/deploy.sh and deploy/signup-e2e.sh: the functions below
#   deploy/signup-decide.sh [--live SHA] [--new REV]
#                                             # dry run: print the decision for this checkout (default: the live
#                                             # service's commit against HEAD); runs nothing, changes nothing
#
# After signup_decide: SIGNUP_CHECKS is 1 or 0, SIGNUP_REASON says why, SIGNUP_MATCHES lists the matching files.
# After signup_apply_overrides: SIGNUP_E2E and SIGNUP_SMOKE are 1 or 0, DMA_SIGNUP_E2E / DMA_SIGNUP_SMOKE = 0|1 forcing
# either way. Never prints a secret. Written for bash 3.2.

SIGNUP_PATHS_FILE=${SIGNUP_PATHS_FILE:-$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/signup-paths.txt}

# The patterns of deploy/signup-paths.txt, comments and blank lines dropped, one per line.
SIGNUP_IMPACT_PY=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/signup-impact.py
SIGNUP_HARNESS=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/signup-e2e.sh

signup_patterns() {
  grep -vE '^[[:space:]]*(#|$)' "$SIGNUP_PATHS_FILE"
}

# The commit the live service runs: its image tag, the commit's first 12 hex digits (13:6:7a). Empty when unreadable.
signup_live_sha() {  # gcloud-function
  local image tag
  image=$("$1" run services describe dma-server --region="${R:-us-central1}" \
    --format='value(spec.template.spec.containers[0].image)' 2>/dev/null) || return 0
  tag=${image##*:}
  [[ $tag =~ ^[0-9a-f]{7,40}$ ]] && echo "$tag"
  return 0
}

signup_decide() {  # live-sha new-rev
  local live=$1 new=${2:-HEAD} changed
  SIGNUP_CHECKS=1 SIGNUP_MATCHES= SIGNUP_LOCAL_LIST= SIGNUP_PROD_LIST= SIGNUP_SCOPED=0
  if [ -z "$live" ]; then
    SIGNUP_REASON="the live commit could not be read from the dma-server service: running both to be safe"
  elif ! git cat-file -e "$live^{commit}" 2>/dev/null; then
    SIGNUP_REASON="the live commit $live is not in this checkout: running both to be safe"
  elif ! git merge-base --is-ancestor "$live" "$new" 2>/dev/null; then
    SIGNUP_REASON="the live commit $live is not an ancestor of $(git rev-parse --short=12 "$new"): running both to be safe"
  else
    changed=$(git diff --name-only "$live" "$new") || {
      SIGNUP_REASON="could not diff $live against $new: running both to be safe"; return 0; }
    SIGNUP_MATCHES=$(printf '%s\n' "$changed" | grep -E -f <(signup_patterns) || true)
    if [ -n "$SIGNUP_MATCHES" ]; then
      SIGNUP_REASON="sign-up areas changed since $live: shared or unclassified, full suite"
      local plan
      plan=$(printf '%s\n' "$SIGNUP_MATCHES" | python3 "$SIGNUP_IMPACT_PY" "$live" "$new") || plan=full
      if [[ "$plan" =~ ^[a-z0-9_,]*[|][a-z0-9_,]*$ ]]; then
        SIGNUP_SCOPED=1
        SIGNUP_LOCAL_LIST=${plan%%|*}
        SIGNUP_PROD_LIST=${plan#*|}
        SIGNUP_REASON="affected scenarios since $live"
        if [ -z "$SIGNUP_LOCAL_LIST" ]; then
          SIGNUP_CHECKS=0
          SIGNUP_REASON="no affected sign-up behavior since $live"
        fi
      fi
    else
      SIGNUP_CHECKS=0
      SIGNUP_REASON="no sign-up change since the live commit $live ($(printf '%s\n' "$changed" | grep -c . || true) files changed)"
    fi
  fi
}

# DMA_SIGNUP_E2E / DMA_SIGNUP_SMOKE = 0|1 force either check; unset (or empty) follows the diff. Returns 2 on a bad value.
signup_apply_overrides() {
  local v name
  for name in DMA_SIGNUP_E2E DMA_SIGNUP_SMOKE; do
    eval "v=\${$name:-}"
    case $v in ''|0|1) ;; *) echo "$name must be 0 or 1, not '$v' (Bible 13:13:10k)" >&2; return 2 ;; esac
  done
  SIGNUP_E2E=${DMA_SIGNUP_E2E:-$SIGNUP_CHECKS}
  local smoke=$SIGNUP_CHECKS
  if [ "$SIGNUP_SCOPED" = 1 ] && [ -z "$SIGNUP_PROD_LIST" ]; then smoke=0; fi
  SIGNUP_SMOKE=${DMA_SIGNUP_SMOKE:-$smoke}
  SIGNUP_LOCAL_ARGS=()
  SIGNUP_PROD_ARGS=()
  # 13:19:2b: the public copy has no sign-up harness, so there is nothing to run, forced or not.
  if [ ! -f "$SIGNUP_HARNESS" ]; then
    SIGNUP_CHECKS=0 SIGNUP_E2E=0 SIGNUP_SMOKE=0 SIGNUP_LOCAL_LIST= SIGNUP_PROD_LIST=
    SIGNUP_REASON="this checkout has no sign-up harness (deploy/signup-e2e.sh)"
  fi
  if [ -n "$SIGNUP_LOCAL_LIST" ] && [ -z "${DMA_SIGNUP_E2E:-}" ]; then SIGNUP_LOCAL_ARGS=(--scenarios "$SIGNUP_LOCAL_LIST"); fi
  if [ -n "$SIGNUP_PROD_LIST" ] && [ -z "${DMA_SIGNUP_SMOKE:-}" ]; then SIGNUP_PROD_ARGS=(--scenarios "$SIGNUP_PROD_LIST"); fi
}

signup_report() {
  local w
  echo "sign-up checks (Bible 13:13:10k): $([ "$SIGNUP_CHECKS" = 1 ] && echo ON || echo OFF): $SIGNUP_REASON"
  [ -n "$SIGNUP_MATCHES" ] && printf '%s\n' "$SIGNUP_MATCHES" | sed 's/^/  /'
  if [ ${#SIGNUP_LOCAL_ARGS[@]} -gt 0 ]; then echo "  pre-deploy scenarios: $SIGNUP_LOCAL_LIST"; fi
  if [ ${#SIGNUP_PROD_ARGS[@]} -gt 0 ]; then echo "  production scenarios: $SIGNUP_PROD_LIST"; fi
  for w in E2E SMOKE; do
    eval "local forced=\${DMA_SIGNUP_$w:-} now=\$SIGNUP_$w"
    [ -n "$forced" ] && echo "  DMA_SIGNUP_$w=$forced forces the $( [ $w = E2E ] && echo pre-deploy E2E || echo production smoke) $( [ "$now" = 1 ] && echo on || echo off)"
  done
  echo "  pre-deploy E2E: $([ "$SIGNUP_E2E" = 1 ] && echo run || echo skip); production smoke: $([ "$SIGNUP_SMOKE" = 1 ] && echo run || echo skip)"
}

# ---------------------------------------------------------------- dry run when executed, not sourced
if [ "${BASH_SOURCE[0]}" = "$0" ]; then
  set -euo pipefail
  cd "$(dirname "$0")/.."
  . deploy/config.sh  # 13:19:2a (from the repository root)
  config_need DMA_GCP_PROJECT
  P=$DMA_GCP_PROJECT
  R=${DMA_GCP_REGION:-us-central1}
  ACCT=${DMA_GCP_ACCOUNT:+--account=$DMA_GCP_ACCOUNT}
  g() { gcloud --project="$P" $ACCT --quiet "$@"; }
  LIVE= LIVE_SET= NEW=HEAD
  while [ $# -gt 0 ]; do
    case $1 in
      --live) LIVE=$2 LIVE_SET=1; shift ;;
      --new) NEW=$2; shift ;;
      *) echo "usage: $0 [--live SHA] [--new REV]" >&2; exit 2 ;;
    esac
    shift
  done
  [ -n "$LIVE_SET" ] || LIVE=$(signup_live_sha g)
  echo "dry run: live ${LIVE:-unknown} -> $(git rev-parse --short=12 "$NEW")"
  signup_decide "$LIVE" "$NEW"
  signup_apply_overrides
  signup_report
fi
