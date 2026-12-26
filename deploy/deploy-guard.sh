#!/bin/bash
# Implements 13:6:7, 13:6:7d, 12:1:4b — the deploy's guards, sourced by deploy/deploy.sh: one deploy at a time (a lock
# object created only if absent), and the minute sweep resumed on every exit when this deploy paused it or found it
# paused. Needs `g` (gcloud with the project), `R` (the region) and `GUARD_LOCK` (gs://…/deploy/lock) from the caller;
# deploy/deploy-guard.test.sh stubs `g`. Written for the bash 3.2 that macOS ships.

# A lock older than this was left by a deploy that died (13:6:7: none takes this long).
GUARD_STALE_SECS=${GUARD_STALE_SECS:-5400}
GUARD_LOCK_GEN=
SWEEP_HELD=
SWEEP_FOUND_PAUSED=
GUARD_TMP=

guard_now() { date -u +%s; }

# Creates the lock only if no object is there (generation 0), or replaces a stale one only if it is unchanged.
guard_lock_take() {  # tag
  local body gen info started holder age
  body="tag=$1 host=$(hostname 2>/dev/null || echo unknown) started=$(guard_now)"
  GUARD_TMP=${GUARD_TMP:-$(mktemp -d)}
  printf '%s\n' "$body" >"$GUARD_TMP/lock"
  if g storage cp --if-generation-match=0 "$GUARD_TMP/lock" "$GUARD_LOCK" >/dev/null 2>&1; then
    GUARD_LOCK_GEN=$(g storage objects describe "$GUARD_LOCK" --format='value(generation)' 2>/dev/null)
    return 0
  fi
  info=$(g storage cat "$GUARD_LOCK" 2>/dev/null || true)
  gen=$(g storage objects describe "$GUARD_LOCK" --format='value(generation)' 2>/dev/null || true)
  started=$(printf '%s' "$info" | sed -n 's/.*started=\([0-9]*\).*/\1/p')
  holder=$(printf '%s' "$info" | sed -n 's/^\(tag=[^ ]* host=[^ ]*\).*/\1/p')
  age=$(( $(guard_now) - ${started:-0} ))
  if [ -n "$started" ] && [ -n "$gen" ] && [ "$age" -gt "$GUARD_STALE_SECS" ]; then
    echo "!! the deploy lock ($holder) is $((age / 60)) minutes old: taking it over as left by a deploy that died (Bible 13:6:7d)" >&2
    if g storage cp --if-generation-match="$gen" "$GUARD_TMP/lock" "$GUARD_LOCK" >/dev/null 2>&1; then
      GUARD_LOCK_GEN=$(g storage objects describe "$GUARD_LOCK" --format='value(generation)' 2>/dev/null)
      return 0
    fi
  fi
  echo "refusing: another deploy is running (${holder:-unknown holder}, started $((age / 60)) minutes ago; lock $GUARD_LOCK, Bible 13:6:7d)" >&2
  return 1
}

# Deletes the lock only while it is still this deploy's.
guard_lock_release() {
  [ -n "$GUARD_LOCK_GEN" ] || return 0
  g storage rm --if-generation-match="$GUARD_LOCK_GEN" "$GUARD_LOCK" >/dev/null 2>&1 ||
    echo "the deploy lock was not this deploy's any more; left as it is" >&2
  GUARD_LOCK_GEN=
}

# 12:1:4b: the sweep pauses while a new revision starts. Found paused, it is this deploy's to resume.
guard_sweep_pause() {
  local state
  state=$(g scheduler jobs describe dma-sweep --location="$R" --format='value(state)' 2>/dev/null || true)
  case $state in
    ENABLED) g scheduler jobs pause dma-sweep --location="$R" >/dev/null && SWEEP_HELD=1 ;;
    PAUSED)
      SWEEP_HELD=1 SWEEP_FOUND_PAUSED=1
      echo "!!" >&2
      echo "!! dma-sweep was ALREADY PAUSED when this deploy started: no nudges, timeouts, film dispatch or erasures" >&2
      echo "!! ran meanwhile. This deploy resumes it when it ends (Bible 13:6:7d)." >&2
      echo "!!" >&2 ;;
  esac
  return 0
}

# Resumes the sweep when this deploy holds it; DMA_KEEP_SWEEP_PAUSED=1 leaves it paused on purpose.
guard_sweep_resume() {
  [ -n "$SWEEP_HELD" ] || return 0
  if [ "${DMA_KEEP_SWEEP_PAUSED:-}" = 1 ]; then
    echo "!! DMA_KEEP_SWEEP_PAUSED=1: dma-sweep left PAUSED; resume it with: gcloud scheduler jobs resume dma-sweep --location=$R" >&2
    return 0
  fi
  if g scheduler jobs resume dma-sweep --location="$R" >/dev/null 2>&1; then
    SWEEP_HELD=
    [ -n "$SWEEP_FOUND_PAUSED" ] && echo "!! dma-sweep resumed (it had been found paused; Bible 13:6:7d)" >&2
  else
    echo "!! COULD NOT RESUME dma-sweep: run gcloud scheduler jobs resume dma-sweep --location=$R" >&2
  fi
  return 0
}

# The one exit handler: on every exit, whatever its status.
guard_exit() {
  local st=$?
  guard_sweep_resume
  guard_lock_release
  [ -n "$GUARD_TMP" ] && rm -rf "$GUARD_TMP"
  [ -n "${TMP:-}" ] && rm -rf "$TMP"
  return $st
}
guard_install() {
  trap guard_exit EXIT
  # A stop by signal exits, which runs the handler above.
  trap 'exit 130' INT
  trap 'exit 143' TERM
}
