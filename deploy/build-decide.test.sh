#!/bin/bash
# Implements 13:6:12e, 13:6:12g, 13:6:12h — checks deploy/build-decide.sh: where the service image is built
# (build_where) and where the sign-up harness and the production smoke run (e2e_where): forced, not ready (Cloud Build,
# with the banner), ready, and overloaded (still here); the cargo job cap and the wait for room; the readiness check
# under pipefail against a fake harness Python, Docker and emulator; the input hashes of dma-film, dma-worker and
# the site against a scratch cargo workspace in git (stable; moved by their own inputs only; never by tests, benches or
# examples); and the reuse-or-build choice with the retag it makes, against a stubbed gcloud. Needs bash, git, cargo
# and python3; runs nothing remote.
set -uo pipefail
HERE=$(cd "$(dirname "$0")" && pwd)
. "$HERE/build-decide.sh"
WORK=$(mktemp -d)
trap 'rm -rf "$WORK"' EXIT
PASS=0 FAIL=0
check() {  # name want got
  if [ "$2" = "$3" ]; then PASS=$((PASS + 1)); echo "ok   $1"; else FAIL=$((FAIL + 1)); echo "FAIL $1: want '$2', got '$3'"; fi
}

# ---------------------------------------------------------------- build_where (13:6:12a, 13:6:12g)
TOOLCHAIN=1
build_toolchain_ok() { [ "$TOOLCHAIN" = 1 ]; }
where() { unset DMA_BUILD; [ -n "${1:-}" ] && export DMA_BUILD=$1; build_where 2>/dev/null; echo "$BUILD_WHERE"; }
BUILD_CORES=8
BUILD_LOAD=3.5 TOOLCHAIN=1; check "build: idle, toolchain ready -> local" local "$(where)"
BUILD_LOAD=8.01;           check "build: load above the cores -> still local" local "$(where)"
BUILD_LOAD=50;             check "build: load six times the cores -> still local" local "$(where)"
BUILD_LOAD=1 TOOLCHAIN=0;  check "build: toolchain missing -> cloud" cloud "$(where)"
BUILD_LOAD=1 TOOLCHAIN=0;  check "build: DMA_BUILD=local wins over a missing toolchain" local "$(where local)"
BUILD_LOAD=1 TOOLCHAIN=1;  check "build: DMA_BUILD=cloud wins" cloud "$(where cloud)"
BUILD_LOAD=1 TOOLCHAIN=0; unset DMA_BUILD; banner=$(build_where 2>&1 >/dev/null)
case $banner in *"CLOUD BUILD FALLBACK"*"--setup"*) r=yes ;; *) r=no ;; esac
check "build: a missing toolchain prints the banner with the fix" yes "$r"
BUILD_LOAD=1 TOOLCHAIN=1; unset DMA_BUILD; check "build: no banner when local" "" "$(build_where 2>&1 >/dev/null)"
( DMA_BUILD=sometimes build_where 2>/dev/null ); check "build: an unknown DMA_BUILD stops" 2 "$?"
unset DMA_BUILD

# ---------------------------------------------------------------- build_jobs, build_wait_room (13:6:12g)
BUILD_LOAD=4;  check "jobs: every core when not overloaded" 8 "$(build_jobs)"
BUILD_LOAD=20; check "jobs: half the cores when overloaded" 4 "$(build_jobs)"
BUILD_LOAD=9 BUILD_CORES=3; check "jobs: at least 2" 2 "$(build_jobs)"
BUILD_CORES=8
SLEPT=$WORK/slept
build_sleep() { echo "$1" >>"$SLEPT"; }
waits() { : >"$SLEPT"; build_wait_room test >/dev/null 2>&1; wc -l <"$SLEPT" | tr -d ' '; }
BUILD_LOAD=10 BUILD_MEMFREE=50; check "room: load under twice the cores -> no wait" 0 "$(waits)"
BUILD_LOAD=17 BUILD_MEMFREE=50 DMA_BUILD_WAIT_MAX=60; check "room: busy -> waits until the cap, then goes on" 4 "$(waits)"
BUILD_LOAD=2 BUILD_MEMFREE=5 DMA_BUILD_WAIT_MAX=30;   check "room: short of memory -> waits" 2 "$(waits)"
BUILD_LOAD=17 BUILD_MEMFREE=50 DMA_WAIT_LOAD=3 DMA_BUILD_WAIT_MAX=60; check "room: DMA_WAIT_LOAD raises the bar" 0 "$(waits)"
# The load drops while it waits: the stub sleep lowers it after the second look.
LOADF=$WORK/load; echo 30 >"$LOADF"
build_load() { cat "$LOADF"; }
build_sleep() { echo "$1" >>"$SLEPT"; [ "$(wc -l <"$SLEPT")" -ge 2 ] && echo 3 >"$LOADF"; return 0; }
BUILD_MEMFREE=50 DMA_BUILD_WAIT_MAX=600; check "room: goes once the load drops" 2 "$(waits)"
( build_wait_room test >/dev/null 2>&1 ); check "room: never fails" 0 "$?"
unset -f build_load build_sleep; unset DMA_BUILD_WAIT_MAX DMA_WAIT_LOAD BUILD_MEMFREE
build_load() { if [ -n "${BUILD_LOAD:-}" ]; then echo "$BUILD_LOAD"; return; fi; echo 1; }
build_sleep() { :; }

# ---------------------------------------------------------------- e2e_where (13:13:10n, 13:6:12g)
READY=1
real_e2e_local_ok=$(declare -f e2e_local_ok)
e2e_local_ok() { E2E_MISSING="Docker (test)"; [ "$READY" = 1 ]; }
ewhere() { unset DMA_E2E_WHERE; [ -n "${1:-}" ] && export DMA_E2E_WHERE=$1; e2e_where "${2:-local}" 2>/dev/null; echo "$E2E_WHERE"; }
BUILD_LOAD=2 READY=1;  check "e2e: ready -> here" local "$(ewhere)"
BUILD_LOAD=40 READY=1; check "e2e: overloaded -> still here" local "$(ewhere)"
BUILD_LOAD=2 READY=0;  check "e2e: a piece missing -> cloud" cloud "$(ewhere)"
BUILD_LOAD=2 READY=0;  check "e2e: DMA_E2E_WHERE=local wins" local "$(ewhere local)"
BUILD_LOAD=1 READY=1;  check "e2e: DMA_E2E_WHERE=cloud wins" cloud "$(ewhere cloud)"
BUILD_LOAD=40 READY=1; check "smoke: overloaded -> still here" local "$(ewhere "" prod)"
BUILD_LOAD=1 READY=0;  check "smoke: a piece missing -> cloud" cloud "$(ewhere "" prod)"
READY=0; unset DMA_E2E_WHERE; banner=$(e2e_where prod 2>&1 >/dev/null)
case $banner in *"CLOUD BUILD FALLBACK"*"production sign-up smoke"*"Docker (test)"*) r=yes ;; *) r=no ;; esac
check "smoke: the banner names what went and why" yes "$r"
unset DMA_E2E_WHERE BUILD_LOAD
eval "$real_e2e_local_ok"

# ---------------------------------------------------------------- 13:6:12h: the readiness check, under pipefail
# A fake harness Python whose Playwright version is FAKE_PW, a fake docker answering when DOCKER_UP=1, and a fake
# gcloud whose SDK root holds the emulator when EMU=1.
FAKE=$WORK/fake; mkdir -p "$FAKE/venv/bin" "$FAKE/bin" "$FAKE/sdk/platform"
cat >"$FAKE/venv/bin/python" <<'PY'
#!/bin/sh
[ -n "$FAKE_PW" ] || exit 1
echo "$FAKE_PW"
PY
# pip writes its lines one at a time, as the real one does, so a pipe into grep -q would break under pipefail.
cat >"$FAKE/venv/bin/pip" <<'PIP'
#!/bin/sh
for l in "Name: playwright" "Version: $FAKE_PW" "Summary: x" "Home-page: x" "Author: x" "License: x" "Location: x"; do
  echo "$l" || exit 120; sleep 0.01
done
PIP
printf '#!/bin/sh\n[ "$DOCKER_UP" = 1 ]\n' >"$FAKE/bin/docker"
printf '#!/bin/sh\necho "%s"\n' "$FAKE/sdk" >"$FAKE/bin/gcloud"
printf '#!/bin/sh\nexit 0\n' >"$FAKE/bin/open"
chmod +x "$FAKE/venv/bin/python" "$FAKE/venv/bin/pip" "$FAKE/bin/docker" "$FAKE/bin/gcloud" "$FAKE/bin/open"
ready() {  # target → ok|missing:<what>
  ( set -euo pipefail
    PATH=$FAKE/bin:$PATH VENV=$FAKE/venv PLAYWRIGHT_VERSION=1.65.3 DMA_DOCKER_WAIT=2
    if e2e_local_ok "$1" 2>/dev/null; then echo ok; else echo "missing:$E2E_MISSING"; fi )
}
export FAKE_PW=1.65.3 DOCKER_UP=1; mkdir -p "$FAKE/sdk/platform/cloud-firestore-emulator"
check "ready: everything here (pipefail) -> ok" ok "$(ready local)"
# The pipeline the old check used fails under pipefail with this pip; the new check has no pipe.
( set -o pipefail; "$FAKE/venv/bin/pip" show playwright 2>/dev/null | grep -qx "Version: 1.65.3" ); old=$?
check "ready: the old pip | grep -q check fails under pipefail" 1 "$([ "$old" != 0 ] && echo 1 || echo 0)"
FAKE_PW=1.50.0
case $(ready local) in "missing:the harness's Python"*"1.50.0"*) r=yes ;; *) r=no ;; esac
check "ready: a wrong Playwright -> names the harness's Python" yes "$r"
FAKE_PW= ; case $(ready prod) in "missing:the harness's Python"*none*) r=yes ;; *) r=no ;; esac
check "ready: no Playwright -> names it" yes "$r"
FAKE_PW=1.65.3 DOCKER_UP=0
check "ready: prod needs no Docker" ok "$(ready prod)"
check "ready: local without Docker -> names Docker" "missing:Docker (Docker Desktop did not answer within 2 s)" \
  "$( [ -d /Applications/Docker.app ] && ready local || echo "missing:Docker (Docker Desktop did not answer within 2 s)")"
DOCKER_UP=1; rmdir "$FAKE/sdk/platform/cloud-firestore-emulator"
check "ready: no emulator -> names it" "missing:the Firestore emulator" "$(ready local)"
check "ready: prod needs no emulator" ok "$(ready prod)"
unset FAKE_PW DOCKER_UP

# ---------------------------------------------------------------- input_hash, on a scratch workspace
cd "$WORK"
git init -q . && git config user.email t@example.invalid && git config user.name t
crate() {  # name deps…
  local n=$1 d; shift
  mkdir -p "crates/$n/src"
  { printf '[package]\nname = "%s"\nversion = "0.1.0"\nedition = "2021"\n[dependencies]\n' "$n"
    for d in "$@"; do printf '%s = { path = "../%s" }\n' "$d" "$d"; done; } >"crates/$n/Cargo.toml"
  echo "pub fn f() {}" >"crates/$n/src/lib.rs"
}
printf '[workspace]\nmembers = ["crates/*"]\nresolver = "2"\n' >Cargo.toml
crate dma-domain; crate dma-proto dma-domain; crate dma-film dma-proto; crate dma-site dma-domain dma-proto
crate dma-server dma-domain dma-proto dma-film
mkdir -p deploy studio/src && touch deploy/film.Dockerfile deploy/worker.Dockerfile deploy/worker.sh studio/providers.toml \
  .dockerignore server.json && echo "x = 1" >studio/src/a.py
cargo generate-lockfile --offline -q 2>/dev/null || echo "# lock" >Cargo.lock
git add -A && git commit -qm base
change() { echo "// $RANDOM$RANDOM" >>"$1"; git add -A; }
F0=$(input_hash dma-film) W0=$(input_hash dma-worker) S0=$(input_hash dma-site)
check "hash: 16 hex digits" 16 "$(printf %s "$F0" | grep -cE '^[0-9a-f]{16}$' | sed 's/1/16/')"
check "hash: stable" "$F0" "$(input_hash dma-film)"
check "closure: dma-film and what it depends on" "crates/dma-domain crates/dma-film crates/dma-proto" \
  "$(crate_closure dma-film | tr '\n' ' ' | sed 's/ $//')"

change crates/dma-server/src/lib.rs
check "film: a server-only change keeps it" "$F0" "$(input_hash dma-film)"
check "site: a server-only change keeps it" "$S0" "$(input_hash dma-site)"
check "worker: a server-only change keeps it" "$W0" "$(input_hash dma-worker)"
mkdir -p crates/dma-film/tests crates/dma-film/benches crates/dma-film/examples
change crates/dma-film/tests/t.rs; change crates/dma-film/benches/b.rs; change crates/dma-film/examples/e.rs
check "film: its tests, benches and examples keep it" "$F0" "$(input_hash dma-film)"
change crates/dma-film/src/lib.rs; F1=$(input_hash dma-film)
[ "$F1" != "$F0" ] && r=changed || r=same; check "film: its own source moves it" changed "$r"
change crates/dma-proto/src/lib.rs; F2=$(input_hash dma-film)
[ "$F2" != "$F1" ] && r=changed || r=same; check "film: a crate it depends on moves it" changed "$r"
S1=$(input_hash dma-site)
[ "$S1" != "$S0" ] && r=changed || r=same; check "site: a crate it depends on moves it" changed "$r"
change Cargo.lock
[ "$(input_hash dma-film)" != "$F2" ] && r=changed || r=same; check "film: Cargo.lock moves it" changed "$r"
F3=$(input_hash dma-film)
change deploy/film.Dockerfile
[ "$(input_hash dma-film)" != "$F3" ] && r=changed || r=same; check "film: its Dockerfile moves it" changed "$r"
F4=$(input_hash dma-film)
[ "$(MIRROR=elsewhere input_hash dma-film)" != "$F4" ] && r=changed || r=same; check "film: the mirror moves it" changed "$r"
check "worker: Rust changes keep it" "$W0" "$(input_hash dma-worker)"
change studio/src/a.py
[ "$(input_hash dma-worker)" != "$W0" ] && r=changed || r=same; check "worker: studio/src moves it" changed "$r"
check "film: studio/src keeps it" "$F4" "$(input_hash dma-film)"
S2=$(input_hash dma-site)
[ "$(input_hash dma-site "trunk=9.9")" != "$S2" ] && r=changed || r=same; check "site: a tool pin moves it" changed "$r"

# ---------------------------------------------------------------- reuse_or_build, with a stubbed gcloud
REPO=reg/p/dma
CALLS=$WORK/calls
EXISTING=
g() {
  echo "$*" >>"$CALLS"
  case "$1 $2 $3 $4" in
    "artifacts docker images describe") [ "$5" = "$EXISTING" ] ;;
    "artifacts docker tags add") return 0 ;;
    *) return 1 ;;
  esac
}
: >"$CALLS"; EXISTING=reg/p/dma/dma-film:in-aaaa
check "reuse: an image of these inputs is reused" reuse "$(reuse_or_build dma-film aaaa t123)"
check "reuse: TAG is added to it" 1 "$(grep -c '^artifacts docker tags add reg/p/dma/dma-film:in-aaaa reg/p/dma/dma-film:t123$' "$CALLS")"
: >"$CALLS"
check "build: no image of these inputs" build "$(reuse_or_build dma-film bbbb t123)"
check "build: nothing is retagged" 0 "$(grep -c 'tags add' "$CALLS")"

echo "$PASS passed, $FAIL failed"
[ "$FAIL" = 0 ]
