# Implements 13:6:12a, 13:6:12c, 13:6:12d, 13:6:12g, 13:6:12h, 13:13:10n — the image builds' decisions, sourced by
# deploy/build.sh, deploy/signup-e2e.sh and deploy/build-decide.test.sh: where the service image is built, the input
# hash that lets an unchanged dma-film or dma-worker image be reused, where the sign-up harness and the production smoke
# run, and how local work keeps out of the way (low priority, waiting for room) instead of going to Cloud Build. Nothing
# here builds, pushes or calls the network. Written for the bash 3.2 that macOS ships.

DMA_BUILD_HOME=${DMA_BUILD_HOME:-$HOME/.cache/dma-build}
VENV=${DMA_E2E_VENV:-$DMA_BUILD_HOME/e2e-venv}

# The 1-minute load average, the core count and the share of memory free (percent); tests set BUILD_LOAD, BUILD_CORES
# and BUILD_MEMFREE.
build_load() {
  if [ -n "${BUILD_LOAD:-}" ]; then echo "$BUILD_LOAD"; return; fi
  sysctl -n vm.loadavg 2>/dev/null | awk '{print $2}' || uptime | sed -E 's/.*load averages?: *([0-9.]+).*/\1/'
}
build_cores() {
  if [ -n "${BUILD_CORES:-}" ]; then echo "$BUILD_CORES"; return; fi
  sysctl -n hw.ncpu 2>/dev/null || nproc 2>/dev/null || echo 1
}
build_memfree() {
  if [ -n "${BUILD_MEMFREE:-}" ]; then echo "$BUILD_MEMFREE"; return; fi
  sysctl -n kern.memorystatus_level 2>/dev/null || echo 100
}
# True when the load average is above the core count (1:3:12).
build_overloaded() { awk -v l="$(build_load)" -v c="$(build_cores)" 'BEGIN { exit !(l > c) }'; }

# 13:6:12g: run the calling script again at low priority, once: lowpri_reexec /abs/path/script "$@".
# DMA_LOWPRI is set on the second run; DMA_LOWPRI=off skips it.
lowpri_reexec() {
  [ -n "${DMA_LOWPRI:-}" ] && return 0
  export DMA_LOWPRI=on
  if command -v taskpolicy >/dev/null 2>&1; then exec nice -n 10 taskpolicy -c utility "$@"; fi
  exec nice -n 10 "$@"
}

# 13:6:12g: cargo's job count: every core, or half of them (at least 2) while the load is above the core count.
build_jobs() {
  local c; c=$(build_cores)
  if build_overloaded; then c=$((c / 2)); [ "$c" -lt 2 ] && c=2; fi
  echo "$c"
}

# 13:6:12g: wait while the machine is very busy (load above DMA_WAIT_LOAD x cores, default 2) or short of memory (under
# 10 % free), looking every 15 s and saying so once a minute, for at most DMA_BUILD_WAIT_MAX seconds (default 600);
# then go ahead here anyway. Never hands work off. build_sleep is a function so tests can replace it.
build_sleep() { sleep "$1"; }
build_wait_room() {  # what
  local max=${DMA_BUILD_WAIT_MAX:-600} f=${DMA_WAIT_LOAD:-2} waited=0 said=-60
  while awk -v l="$(build_load)" -v c="$(build_cores)" -v f="$f" -v m="$(build_memfree)" \
      'BEGIN { exit !(l > f * c || m < 10) }'; do
    if [ "$waited" -ge "$max" ]; then
      echo "$1: still busy after ${waited}s (load $(build_load), $(build_memfree)% memory free); going ahead here at low priority" >&2
      return 0
    fi
    if [ $((waited - said)) -ge 60 ]; then
      echo "$1: waiting for room (load $(build_load) on $(build_cores) cores, $(build_memfree)% memory free; up to ${max}s)" >&2
      said=$waited
    fi
    build_sleep 15; waited=$((waited + 15))
  done
  [ "$waited" -gt 0 ] && echo "$1: room after ${waited}s" >&2
  return 0
}

# 13:6:12g: the loud line when work goes to Cloud Build because this machine cannot do it.
cloud_fallback() {  # what why fix
  {
    echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!"
    echo "!!! CLOUD BUILD FALLBACK (Bible 13:6:12g): $1 goes to Cloud Build, which costs money"
    echo "!!! because $2"
    [ -n "${3:-}" ] && echo "!!! fix: $3"
    echo "!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!!"
  } >&2
}

# 13:6:12a, 13:6:12g: where the service image is built. Sets BUILD_WHERE (local|cloud) and BUILD_WHY; never cloud for
# load. The toolchain check is build_toolchain_ok (deploy/build.sh defines it; tests stub it).
build_where() {
  case ${DMA_BUILD:-auto} in
    local) BUILD_WHERE=local BUILD_WHY="DMA_BUILD=local" ;;
    cloud) BUILD_WHERE=cloud BUILD_WHY="DMA_BUILD=cloud" ;;
    auto|"")
      if ! build_toolchain_ok; then
        BUILD_WHERE=cloud BUILD_WHY="the local toolchain is incomplete"
        cloud_fallback "the service image" "$BUILD_WHY" "deploy/build.sh --setup (deploy/build.sh --check lists what is missing)"
      else
        BUILD_WHERE=local BUILD_WHY="toolchain ready; load $(build_load) on $(build_cores) cores, at low priority"
      fi ;;
    *) echo "DMA_BUILD is local, cloud or auto, not '$DMA_BUILD'" >&2; return 2 ;;
  esac
}

# 13:6:12h: can the harness run here? local needs the harness's Python (with the harness image's Playwright,
# PLAYWRIGHT_VERSION, set by the caller), the Firestore emulator and Docker (Docker Desktop is started when installed,
# for up to DMA_DOCKER_WAIT seconds, default 180); prod needs the Python alone. No pipes, so pipefail cannot trip it.
# Sets E2E_MISSING to what is missing.
e2e_python_ok() {
  local v
  v=$("$VENV/bin/python" -c 'import importlib.metadata as m; print(m.version("playwright"))' 2>/dev/null) || v=
  if [ "$v" != "${PLAYWRIGHT_VERSION:-}" ]; then
    E2E_MISSING="the harness's Python ($VENV has Playwright '${v:-none}', the harness image ${PLAYWRIGHT_VERSION:-?})"
    return 1
  fi
}
e2e_docker_ok() {
  docker info >/dev/null 2>&1 && return 0
  if [ ! -d /Applications/Docker.app ]; then E2E_MISSING="Docker (not installed)"; return 1; fi
  local n=${DMA_DOCKER_WAIT:-180} i=0
  echo "starting Docker Desktop (up to ${n} s)" >&2
  open -ga Docker 2>/dev/null || true
  while [ "$i" -lt "$n" ]; do docker info >/dev/null 2>&1 && return 0; build_sleep 1; i=$((i + 1)); done
  E2E_MISSING="Docker (Docker Desktop did not answer within ${n} s)"
  return 1
}
e2e_local_ok() {  # [local|prod]
  E2E_MISSING=
  e2e_python_ok || return 1
  [ "${1:-local}" = prod ] && return 0
  local root
  root=$(gcloud info --format='value(installation.sdk_root)' 2>/dev/null) || root=
  if [ ! -d "$root/platform/cloud-firestore-emulator" ]; then E2E_MISSING="the Firestore emulator"; return 1; fi
  e2e_docker_ok
}

# 13:13:10n, 13:6:12g: where the sign-up harness (local) or the production smoke (prod) runs. Sets E2E_WHERE and
# E2E_WHY; never cloud for load.
e2e_where() {  # [local|prod]
  local what="the sign-up harness"
  [ "${1:-local}" = prod ] && what="the production sign-up smoke"
  case ${DMA_E2E_WHERE:-auto} in
    local) E2E_WHERE=local E2E_WHY="DMA_E2E_WHERE=local" ;;
    cloud) E2E_WHERE=cloud E2E_WHY="DMA_E2E_WHERE=cloud" ;;
    auto|"")
      if ! e2e_local_ok "${1:-local}"; then
        E2E_WHERE=cloud E2E_WHY="this machine lacks ${E2E_MISSING:-a piece of the harness}"
        cloud_fallback "$what" "$E2E_WHY" "deploy/signup-e2e.sh --setup, and Docker Desktop running"
      else
        E2E_WHERE=local E2E_WHY="ready here; load $(build_load) on $(build_cores) cores, at low priority"
      fi ;;
    *) echo "DMA_E2E_WHERE is local, cloud or auto, not '$DMA_E2E_WHERE'" >&2; return 2 ;;
  esac
}

# The workspace crates a package depends on by path, itself included, one per line (crates/<dir>); every crate when
# cargo metadata cannot say.
crate_closure() {  # package
  cargo metadata --format-version 1 --no-deps --offline 2>/dev/null | python3 -c '
import json, os, sys
m = json.load(sys.stdin)
root = m["workspace_root"]
by = {p["name"]: p for p in m["packages"]}
want, seen = [sys.argv[1]], set()
while want:
    n = want.pop()
    if n in seen or n not in by: continue
    seen.add(n)
    want += [d["name"] for d in by[n]["dependencies"] if d.get("path")]
if sys.argv[1] not in seen: sys.exit(1)
for n in sorted(seen):
    print(os.path.relpath(os.path.dirname(by[n]["manifest_path"]), root))
' "$1" || ls -d crates/*/ | sed 's#/$##'
}

# The files an image's Dockerfile copies, as git pathspecs (13:6:12c).
image_inputs() {  # image
  case $1 in
    dma-film)
      echo deploy/film.Dockerfile .dockerignore Cargo.toml Cargo.lock
      git ls-files 'crates/*/Cargo.toml'
      crate_closure dma-film ;;
    dma-worker)
      echo deploy/worker.Dockerfile deploy/worker.sh studio/providers.toml studio/src ;;
    dma-site)  # the service image's site (13:6:12b)
      echo Cargo.toml Cargo.lock server.json
      git ls-files 'crates/*/Cargo.toml'
      crate_closure dma-site ;;
    *) echo "no input list for $1" >&2; return 1 ;;
  esac
}

# 13:6:12c: the first 16 hex digits of a sha256 over the image's name, the mirror, any extra words (tool pins) and git's
# ids of its inputs, less what .dockerignore keeps out of a build (tests, benches, examples).
input_hash() {  # image [extra…]
  local img=$1; shift
  {
    echo "$img ${MIRROR:-} $*"
    # shellcheck disable=SC2046
    git ls-files -s -- $(image_inputs "$img" | tr '\n' ' ') | grep -Ev '	crates/[^/]+/(tests|benches|examples)/'
  } | shasum -a 256 | cut -c1-16
}

# 13:6:12c: reuse an image built from the same inputs, else say it must be built. Needs g() (gcloud) and REPO.
# Prints "reuse" after pointing TAG at the existing version, or "build".
reuse_or_build() {  # image hash tag
  if g artifacts docker images describe "$REPO/$1:in-$2" --format='value(image_summary.digest)' >/dev/null 2>&1; then
    g artifacts docker tags add "$REPO/$1:in-$2" "$REPO/$1:$3" >/dev/null 2>&1 && echo reuse && return 0
    echo build
  else
    echo build
  fi
}
