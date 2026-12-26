#!/bin/bash
# Implements 13:6:12, 13:6:12a, 13:6:12b, 13:6:12c, 13:6:12d, 13:6:12g, 13:6:5a, 13:6:6a, 13:6:8a, 13:14:7m — the one
# image builder for deploy/deploy.sh and deploy/signup-e2e.sh. The service image is cross-compiled on this machine and
# put together with crane, at low priority and after waiting for room, whatever the load; only a missing toolchain sends
# it to Cloud Build, under a loud banner. dma-film and dma-worker are reused when an image of the same inputs exists;
# whatever is left is built in Cloud Build exactly as before (deploy/cloudbuild.yaml).
#
#   deploy/build.sh --tag TAG --out DIR [--images "dma-server dma-worker dma-film"]
#                              # build or reuse; DIR/<image>.ref is the pushed image by digest, written when it is ready
#   deploy/build.sh --setup    # install the local toolchain under ~/.cache/dma-build (13:6:12a)
#   deploy/build.sh --check    # say what of the toolchain is missing; exit 0 when complete
#   deploy/build.sh --smoke REF   # run an image in Docker (linux/amd64): /health answers and / serves the site
#
# DMA_BUILD=local|cloud forces where the service image is built. Pass DMA_GCP_ACCOUNT=<account> to use an account other than
# gcloud's active one, as for deploy/deploy.sh. Never prints a secret or a token. Written for the bash 3.2 that macOS ships.
set -euo pipefail
cd "$(dirname "$0")/.."
. deploy/config.sh  # 13:19:2a (from the repository root)
config_need DMA_GCP_PROJECT
P=$DMA_GCP_PROJECT
R=$DMA_GCP_REGION
ACCT=${DMA_GCP_ACCOUNT:+--account=$DMA_GCP_ACCOUNT}
g() { gcloud --project="$P" $ACCT --quiet "$@"; }
REGISTRY=$R-docker.pkg.dev
REPO=${DMA_REPO:-$REGISTRY/$P/dma}
CACHE=${DMA_CACHE_REPO:-$REGISTRY/$P/dma-cache}
MIRROR=${DMA_MIRROR:-$REGISTRY/$P/dockerhub}
. deploy/build-decide.sh
# 13:6:12g: low priority, so other work keeps the machine first.
lowpri_reexec "$PWD/deploy/build.sh" "$@"

H=$DMA_BUILD_HOME
TOOLS=$H/tools
SYSROOT=$H/sysroot-x86_64
ZT=x86_64-unknown-linux-gnu
# The pins, all read from the Dockerfile and Cargo.lock, so the two paths can never disagree (13:6:12a).
RUST_VERSION=$(sed -n 's/^# rust:\([0-9.]*\)-bookworm$/\1/p' Dockerfile | head -1)
RUST_IMAGE=$(awk '/AS chef$/ {print $2}' Dockerfile | sed "s#\${MIRROR}#$MIRROR#")
TRUNK_VERSION=$(sed -n 's/^ARG TRUNK_VERSION=//p' Dockerfile)
BINARYEN_VERSION=$(sed -n 's/^ARG BINARYEN_VERSION=//p' Dockerfile)
WBG_VERSION=$(sed -n '/^name = "wasm-bindgen"$/{n;s/^version = "\(.*\)"$/\1/p;}' Cargo.lock)
BASE=$(awk '/^FROM / {b=$2} END {print b}' Dockerfile)

# ---------------------------------------------------------------- 13:6:12a: the toolchain
toolchain_report() {  # prints one line per missing piece
  rustup run "$RUST_VERSION" rustc --version >/dev/null 2>&1 || echo "Rust $RUST_VERSION"
  for t in $ZT wasm32-unknown-unknown; do
    rustup target list --toolchain "$RUST_VERSION" --installed 2>/dev/null | grep -qx "$t" || echo "Rust target $t"
  done
  command -v zig >/dev/null || echo "zig (brew install zig)"
  command -v cargo-zigbuild >/dev/null || echo "cargo-zigbuild"
  command -v crane >/dev/null || echo "crane (brew install crane)"
  "$TOOLS/bin/trunk" --version 2>/dev/null | grep -q " $TRUNK_VERSION$" || echo "trunk $TRUNK_VERSION"
  "$TOOLS/bin/wasm-bindgen" --version 2>/dev/null | grep -q " $WBG_VERSION$" || echo "wasm-bindgen $WBG_VERSION"
  "$TOOLS/bin/wasm-opt" --version 2>/dev/null | grep -q "($BINARYEN_VERSION)" || echo "wasm-opt $BINARYEN_VERSION"
  [ -f "$SYSROOT/usr/lib/x86_64-linux-gnu/libssl.so.3" ] && [ -f "$SYSROOT/usr/include/openssl/ssl.h" ] ||
    echo "the amd64 OpenSSL from $RUST_IMAGE"
}
build_toolchain_ok() { [ -z "$(toolchain_report)" ]; }

# A temporary Docker config holding a short-lived token for the project's registry; removed on exit.
REG_TMP=
registry_login() {
  [ -n "$REG_TMP" ] && return 0
  REG_TMP=$(mktemp -d)
  export DOCKER_CONFIG=$REG_TMP
  gcloud auth print-access-token $ACCT 2>/dev/null |
    crane auth login "$REGISTRY" -u oauth2accesstoken --password-stdin >/dev/null 2>&1 ||
    { echo "could not sign crane in to $REGISTRY" >&2; return 1; }
}
cleanup() { [ -n "$REG_TMP" ] && rm -rf "$REG_TMP"; return 0; }
trap cleanup EXIT

setup() {
  local missing
  missing=$(toolchain_report)
  [ -z "$missing" ] && { echo "the toolchain is complete"; return 0; }
  echo "installing: $(echo "$missing" | paste -sd, - | sed 's/,/, /g')"
  mkdir -p "$TOOLS/bin"
  rustup toolchain install "$RUST_VERSION" --profile minimal --target "$ZT" --target wasm32-unknown-unknown
  command -v zig >/dev/null || brew install zig
  command -v crane >/dev/null || brew install crane
  command -v cargo-zigbuild >/dev/null || cargo install --locked cargo-zigbuild
  "$TOOLS/bin/trunk" --version 2>/dev/null | grep -q " $TRUNK_VERSION$" ||
    cargo "+$RUST_VERSION" install --locked trunk --version "$TRUNK_VERSION" --root "$TOOLS"
  "$TOOLS/bin/wasm-bindgen" --version 2>/dev/null | grep -q " $WBG_VERSION$" ||
    cargo "+$RUST_VERSION" install --locked wasm-bindgen-cli --version "$WBG_VERSION" --root "$TOOLS"
  if ! "$TOOLS/bin/wasm-opt" --version 2>/dev/null | grep -q "($BINARYEN_VERSION)"; then
    local arch; arch=$(uname -m); [ "$arch" = aarch64 ] && arch=arm64
    curl -fsSL "https://github.com/WebAssembly/binaryen/releases/download/$BINARYEN_VERSION/binaryen-$BINARYEN_VERSION-$arch-macos.tar.gz" |
      tar xz -C "$TOOLS"
    ln -sf "$TOOLS/binaryen-$BINARYEN_VERSION/bin/wasm-opt" "$TOOLS/bin/wasm-opt"
  fi
  if [ ! -f "$SYSROOT/usr/lib/x86_64-linux-gnu/libssl.so.3" ]; then
    registry_login
    rm -rf "$SYSROOT" && mkdir -p "$SYSROOT"
    local L=usr/lib/x86_64-linux-gnu
    crane export --platform linux/amd64 "$RUST_IMAGE" - | tar -x -C "$SYSROOT" usr/include/openssl \
      usr/include/x86_64-linux-gnu/openssl $L/libssl.so $L/libssl.so.3 $L/libcrypto.so $L/libcrypto.so.3
  fi
  missing=$(toolchain_report)
  [ -z "$missing" ] || { echo "still missing: $missing" >&2; return 1; }
  echo "the toolchain is complete"
}

# ---------------------------------------------------------------- 13:6:12b: the local service image
# A reproducible tar of the given paths under the given names: sorted, owner 0:0, folders 0755, files 0644 unless
# executable (0755), the files' own times.
make_layer() {  # out.tar src:name …
  python3 - "$@" <<'PY'
import os, sys, tarfile
out, pairs = sys.argv[1], [a.split(":", 1) for a in sys.argv[2:]]
entries = []
for src, name in pairs:
    if os.path.isdir(src):
        for root, dirs, files in os.walk(src):
            dirs.sort()
            rel = os.path.relpath(root, src)
            base = name if rel == "." else name + "/" + rel
            entries.append((root, base))
            entries += [(os.path.join(root, f), base + "/" + f) for f in sorted(files)]
    else:
        entries.append((src, name))
with tarfile.open(out, "w", format=tarfile.PAX_FORMAT) as tar:
    for path, arc in sorted(entries, key=lambda e: e[1]):
        info = tar.gettarinfo(path, arc)
        info.uid = info.gid = 0
        info.uname = info.gname = ""
        if info.isdir():
            info.mode = 0o755
        elif info.isfile():
            info.mode = 0o755 if os.stat(path).st_mode & 0o111 else 0o644
        info.pax_headers = {}
        info.mtime = int(info.mtime)
        if info.isfile():
            with open(path, "rb") as f:
                tar.addfile(info, f)
        else:
            tar.addfile(info)
PY
}

build_server_local() {  # tag refdir logdir
  local tag=$1 out=$2 logs=$3 sitekey site pids=() t=$SECONDS
  # 13:6:12g: wait for room rather than hand off; fewer cargo jobs while the machine is busy.
  build_wait_room "the service image"
  t=$SECONDS
  export CARGO_BUILD_JOBS; CARGO_BUILD_JOBS=$(build_jobs)
  echo "dma-server: load $(build_load) on $(build_cores) cores, $(build_memfree)% memory free: $CARGO_BUILD_JOBS cargo jobs, nice 10"
  export RUSTUP_TOOLCHAIN=$RUST_VERSION PATH="$TOOLS/bin:$PATH"
  export X86_64_UNKNOWN_LINUX_GNU_OPENSSL_LIB_DIR=$SYSROOT/usr/lib/x86_64-linux-gnu
  export X86_64_UNKNOWN_LINUX_GNU_OPENSSL_INCLUDE_DIR=$SYSROOT/usr/include
  export CFLAGS_x86_64_unknown_linux_gnu="-isystem $SYSROOT/usr/include/x86_64-linux-gnu"
  sitekey=$(input_hash dma-site "rust=$RUST_VERSION trunk=$TRUNK_VERSION wbg=$WBG_VERSION binaryen=$BINARYEN_VERSION")
  site=$H/site/$sitekey
  CARGO_TARGET_DIR=$H/target/server nice -n 5 cargo zigbuild --locked --release -p dma-server --target "$ZT.2.36" \
    >"$logs/server-compile.log" 2>&1 &
  pids+=("$!:$logs/server-compile.log")
  # The Dockerfile's own check before its build (13:6:12b), here for this machine.
  CARGO_TARGET_DIR=$H/target/check nice -n 5 cargo test --locked --release -p dma-proto --lib onboarding_edits \
    >"$logs/server-check.log" 2>&1 &
  pids+=("$!:$logs/server-check.log")
  if [ -f "$site/index.html" ]; then
    echo "site $sitekey: reusing the stored build"
    touch "$site"
  else
    ( rm -rf "$site.tmp" && mkdir -p "$H/site" && cd crates/dma-site &&
      CARGO_TARGET_DIR=$H/target/site nice -n 5 trunk build --release --dist "$site.tmp" && mv "$site.tmp" "$site" ) \
      >"$logs/site.log" 2>&1 &
    pids+=("$!:$logs/site.log")
  fi
  local item fail=0
  for item in "${pids[@]}"; do
    wait "${item%%:*}" || { fail=1; echo "failed: ${item#*:}" >&2; tail -40 "${item#*:}" >&2; }
  done
  [ "$fail" = 0 ] || return 1
  echo "compiled in $((SECONDS - t))s"
  # The last four site builds are kept.
  ls -1t "$H/site" 2>/dev/null | grep -v '\.tmp$' | tail -n +5 | while read -r d; do rm -rf "${H:?}/site/$d"; done
  t=$SECONDS
  make_layer "$logs/bin.tar" "$H/target/server/$ZT/release/dma-server:dma-server"
  make_layer "$logs/site.tar" "$site:site"
  registry_login
  local base stage digest mf
  base=$(crane digest --platform linux/amd64 "$BASE")
  stage=$CACHE/dma-server-stage:$tag
  crane mutate "$(echo "$BASE" | sed 's/[:@].*$//')@$base" --append "$logs/bin.tar" --append "$logs/site.tar" \
    --entrypoint /dma-server --env DMA_SITE_DIR=/site --user nonroot:nonroot --exposed-ports 8080/tcp \
    -t "$stage" >/dev/null 2>>"$logs/crane.log" || { cat "$logs/crane.log" >&2; return 1; }
  # One Docker v2 manifest, as BuildKit pushed with oci-mediatypes=false (13:6:5a): only the media types change.
  mf=$(crane manifest "$stage" | python3 -c '
import json, sys
m = json.load(sys.stdin)
m["mediaType"] = "application/vnd.docker.distribution.manifest.v2+json"
m["config"]["mediaType"] = "application/vnd.docker.container.image.v1+json"
for l in m["layers"]:
    assert l["mediaType"].endswith("tar+gzip"), l["mediaType"]
    l["mediaType"] = "application/vnd.docker.image.rootfs.diff.tar.gzip"
m.pop("annotations", None)
print(json.dumps(m, separators=(",", ":")))')
  echo "$mf" | crane edit manifest "$stage" -m application/vnd.docker.distribution.manifest.v2+json -t "$stage" >/dev/null 2>>"$logs/crane.log"
  crane copy "$stage" "$REPO/dma-server:$tag" >/dev/null 2>>"$logs/crane.log" || { cat "$logs/crane.log" >&2; return 1; }
  digest=$(crane digest "$REPO/dma-server:$tag")
  echo "$REPO/dma-server@$digest" >"$out/dma-server.ref"
  echo "dma-server:$tag pushed in $((SECONDS - t))s ($digest)"
  # 13:6:12b: a persistent target folder over its cap is deleted whole.
  local kb cap=$(( ${DMA_BUILD_CACHE_GB:-20} * 1024 * 1024 ))
  kb=$(du -sk "$H/target" 2>/dev/null | awk '{print $1}')
  if [ "${kb:-0}" -gt "$cap" ]; then
    echo "~/.cache/dma-build/target is $((kb / 1024 / 1024)) GB, over ${DMA_BUILD_CACHE_GB:-20} GB: deleting it"
    rm -rf "${H:?}/target"
  fi
}

# ---------------------------------------------------------------- 13:6:12d: Cloud Build, for what is left
write_ref() {  # image tag outdir
  local d
  d=$(g artifacts docker images describe "$REPO/$1:$2" --format='value(image_summary.digest)')
  [ -n "$d" ] && echo "$REPO/$1@$d" >"$3/$1.ref"
}
build_cloud() {  # tag outdir logdir images…
  local tag=$1 out=$2 logs=$3; shift 3
  local list; list=$(echo "$*" | tr ' ' ':')
  echo "Cloud Build: $*"
  g builds submit --config=deploy/cloudbuild.yaml \
    --substitutions="_REPO=$REPO,_TAG=$tag,_CACHE=$CACHE,_MIRROR=$MIRROR,_IMAGES=$list,_FILM_KEY=${FILM_KEY:-},_WORKER_KEY=${WORKER_KEY:-}" \
    . </dev/null >"$logs/cloud.log" 2>&1 || { cat "$logs/cloud.log" >&2; echo "the Cloud Build failed" >&2; return 1; }
  grep -E '^[0-9a-f-]{36} ' "$logs/cloud.log" || true
  local i; for i in "$@"; do write_ref "$i" "$tag" "$out"; done
}

build() {
  local tag= out= images="dma-server dma-worker dma-film"
  while [ $# -gt 0 ]; do
    case $1 in
      --tag) tag=$2; shift ;;
      --out) out=$2; shift ;;
      --images) images=$2; shift ;;
      *) echo "unknown argument $1" >&2; exit 2 ;;
    esac
    shift
  done
  [ -n "$tag" ] && [ -n "$out" ] || { echo "--tag and --out are needed" >&2; exit 2; }
  mkdir -p "$out"
  local logs; logs=$(mktemp -d)
  local cloud=() img key local_server= t=$SECONDS
  for img in $images; do
    case $img in
      dma-server)
        build_where
        echo "dma-server: built $( [ "$BUILD_WHERE" = local ] && echo here || echo "in Cloud Build") ($BUILD_WHY)"
        if [ "$BUILD_WHERE" = local ]; then local_server=1; else cloud+=(dma-server); fi ;;
      dma-film|dma-worker)
        key=$(input_hash "$img")
        [ "$img" = dma-film ] && FILM_KEY=$key || WORKER_KEY=$key
        if [ "$(reuse_or_build "$img" "$key" "$tag")" = reuse ]; then
          echo "$img: inputs unchanged (in-$key): reusing that image as :$tag"
          write_ref "$img" "$tag" "$out"
        else
          echo "$img: no image of these inputs (in-$key): building it in Cloud Build"
          cloud+=("$img")
        fi ;;
      *) echo "unknown image $img" >&2; exit 2 ;;
    esac
  done
  local pids=()
  if [ ${#cloud[@]} -gt 0 ]; then
    build_cloud "$tag" "$out" "$logs" "${cloud[@]}" >"$logs/cloud-step.log" 2>&1 &
    pids+=("$!:$logs/cloud-step.log")
  fi
  if [ -n "$local_server" ]; then
    build_server_local "$tag" "$out" "$logs" >"$logs/local.log" 2>&1 &
    pids+=("$!:$logs/local.log")
  fi
  local item fail=0
  for item in ${pids[@]+"${pids[@]}"}; do
    if wait "${item%%:*}"; then cat "${item#*:}"; else fail=1; cat "${item#*:}" >&2; fi
  done
  rm -rf "$logs"
  [ "$fail" = 0 ] || { echo "the image build failed" >&2; exit 1; }
  echo "images $tag ready in $((SECONDS - t))s"
}

# ---------------------------------------------------------------- 13:6:12b: the smoke check
smoke() {  # ref
  local ref=$1 port name=dma-smoke-$$ ok=1
  port=$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')
  case $ref in "$REGISTRY"/*)
    local cfg; cfg=$(mktemp -d)
    gcloud auth print-access-token $ACCT 2>/dev/null |
      DOCKER_CONFIG=$cfg docker login -u oauth2accesstoken --password-stdin "https://$REGISTRY" >/dev/null 2>&1
    DOCKER_CONFIG=$cfg docker pull -q --platform linux/amd64 "$ref" >/dev/null
    rm -rf "$cfg" ;;
  esac
  docker run -d --rm --name "$name" --platform linux/amd64 -p "127.0.0.1:$port:8080" -e PORT=8080 "$ref" >/dev/null
  for _ in $(seq 1 60); do curl -fs "http://127.0.0.1:$port/health" >/dev/null 2>&1 && break; sleep 0.5; done
  if curl -fsS "http://127.0.0.1:$port/health"; then echo; else ok=0; fi
  curl -fs "http://127.0.0.1:$port/" | grep -qi '<html' && echo "/ serves the site" || { ok=0; echo "/ does not serve the site"; }
  [ "$ok" = 1 ] || docker logs "$name" 2>&1 | tail -20
  docker rm -f "$name" >/dev/null 2>&1 || true
  [ "$ok" = 1 ]
}

case ${1:-} in
  --setup) setup ;;
  --check) m=$(toolchain_report); if [ -z "$m" ]; then echo "the toolchain is complete"; else echo "missing:"; echo "$m" | sed 's/^/  /'; exit 1; fi ;;
  --smoke) smoke "$2" ;;
  *) build "$@" ;;
esac
