#!/bin/bash
# Implements 13:6:7d — checks deploy/deploy-guard.sh with a stubbed `g`: a fake scheduler job and a fake bucket that
# honours --if-generation-match. Two deploys started together: one gets the lock, the other stops at once. Every exit
# (success, a failed step, a stop by signal) resumes the sweep and lets go of the lock; a sweep found paused is
# resumed with a warning; DMA_KEEP_SWEEP_PAUSED=1 keeps it paused; a stale lock is taken over, a fresh one is not.
# Needs only bash; runs nothing remote.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
PASS=0 FAIL=0
check() {  # name want got
  if [ "$2" = "$3" ]; then PASS=$((PASS + 1)); echo "ok   $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1: want '$2', got '$3'"; fi
}

# The fake project: $WORK/state is the sweep's state, $WORK/obj and $WORK/gen the lock object and its generation.
cat >"$WORK/stub.sh" <<'EOF'
g() {
  local a="$*" match= src= gen
  case $a in
    "scheduler jobs describe dma-sweep "*) cat "$WORK/state" ;;
    "scheduler jobs pause dma-sweep "*) echo PAUSED >"$WORK/state"; echo pause >>"$WORK/calls" ;;
    "scheduler jobs resume dma-sweep "*) echo ENABLED >"$WORK/state"; echo resume >>"$WORK/calls" ;;
    "storage cp "*)
      for x in "$@"; do case $x in --if-generation-match=*) match=${x#*=} ;; gs://*) ;; storage|cp) ;; *) src=$x ;; esac; done
      gen=$(cat "$WORK/gen" 2>/dev/null || echo 0)
      [ "$match" = "$gen" ] || return 1
      cp "$src" "$WORK/obj"; echo $((gen + 7)) >"$WORK/gen" ;;
    "storage objects describe "*) [ -f "$WORK/obj" ] && cat "$WORK/gen" ;;
    "storage cat "*) cat "$WORK/obj" ;;
    "storage rm "*)
      for x in "$@"; do case $x in --if-generation-match=*) match=${x#*=} ;; esac; done
      [ -f "$WORK/obj" ] && [ "$match" = "$(cat "$WORK/gen")" ] || return 1
      rm -f "$WORK/obj"; echo 0 >"$WORK/gen" ;;
    *) echo "unexpected: g $a" >&2; return 1 ;;
  esac
}
EOF
export WORK
reset() {  # sweep state
  echo "$1" >"$WORK/state"; rm -f "$WORK/obj" "$WORK/calls"; echo 0 >"$WORK/gen"
}
# A deploy in a subshell, as deploy.sh uses the guard: install, lock, pause, then the body given.
deploy() {  # body
  bash -c '
    set -euo pipefail
    . "$WORK/stub.sh"; . "$1"; R=us-central1; GUARD_LOCK=gs://b/deploy/lock
    guard_install
    guard_lock_take abc123 || exit 1
    guard_sweep_pause
    eval "$2"
  ' deploy "$HERE/deploy-guard.sh" "$1" 2>"$WORK/err"
}
calls() { cat "$WORK/calls" 2>/dev/null | tr '\n' ' ' | sed 's/ $//'; }

reset ENABLED
deploy 'guard_sweep_resume'; check "a good deploy exits 0" 0 $?
check "it paused, then resumed the sweep once" "pause resume" "$(calls)"
check "the sweep runs after it" ENABLED "$(cat "$WORK/state")"
check "the lock is gone" no "$([ -f "$WORK/obj" ] && echo yes || echo no)"

reset ENABLED
deploy 'false'; check "a failed step fails the deploy" 1 $?
check "a failed step still resumes the sweep" ENABLED "$(cat "$WORK/state")"
check "and lets go of the lock" no "$([ -f "$WORK/obj" ] && echo yes || echo no)"

reset ENABLED
deploy 'echo "the server is not on Firestore; stopping" >&2; exit 1'; check "the not-on-Firestore stop fails" 1 $?
check "it resumes the sweep too" ENABLED "$(cat "$WORK/state")"

reset ENABLED
deploy 'kill -TERM $$; sleep 5'; check "a stop by signal exits 143" 143 $?
check "a stop by signal resumes the sweep" ENABLED "$(cat "$WORK/state")"
check "and lets go of the lock" no "$([ -f "$WORK/obj" ] && echo yes || echo no)"

reset PAUSED
deploy 'true'; check "a deploy that found the sweep paused succeeds" 0 $?
check "it resumes the sweep anyway" ENABLED "$(cat "$WORK/state")"
check "without pausing it again" "resume" "$(calls)"
check "and says loudly it found it paused" yes "$(grep -q 'ALREADY PAUSED' "$WORK/err" && echo yes || echo no)"

reset ENABLED
DMA_KEEP_SWEEP_PAUSED=1 deploy 'true'; check "DMA_KEEP_SWEEP_PAUSED=1 deploys" 0 $?
check "and leaves the sweep paused" PAUSED "$(cat "$WORK/state")"
check "saying so" yes "$(grep -q 'left PAUSED' "$WORK/err" && echo yes || echo no)"

reset ENABLED
deploy 'touch "$WORK/first-in"; sleep 2' &
FIRST=$!
for _ in 1 2 3 4 5 6 7 8 9 10; do [ -f "$WORK/first-in" ] && break; sleep 0.2; done
deploy 'touch "$WORK/second-in"'; check "a second deploy meanwhile is refused" 1 $?
check "before doing anything" no "$([ -f "$WORK/second-in" ] && echo yes || echo no)"
check "saying another deploy is running" yes "$(grep -q 'another deploy is running (tag=abc123' "$WORK/err" && echo yes || echo no)"
wait "$FIRST"; check "the first deploy finishes" 0 $?
check "the sweep runs after both" ENABLED "$(cat "$WORK/state")"
rm -f "$WORK/first-in"

reset ENABLED
printf 'tag=old host=gone started=%s\n' "$(( $(date -u +%s) - 6000 ))" >"$WORK/obj"; echo 3 >"$WORK/gen"
deploy 'true'; check "a lock left 100 minutes ago is taken over" 0 $?
check "and let go at the end" no "$([ -f "$WORK/obj" ] && echo yes || echo no)"

reset ENABLED
printf 'tag=old host=busy started=%s\n' "$(( $(date -u +%s) - 600 ))" >"$WORK/obj"; echo 3 >"$WORK/gen"
deploy 'true'; check "a lock taken 10 minutes ago is not" 1 $?
check "and stays" yes "$([ -f "$WORK/obj" ] && echo yes || echo no)"
check "nor is the sweep touched" "" "$(calls)"

echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
