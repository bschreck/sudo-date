#!/usr/bin/env bash
# Implements 13:6:8a — moves every pinned base image on to its tag's current digest. Each pin is two lines:
#   # rust:1.98-bookworm
#   FROM [--platform=…] ${MIRROR}/library/rust@sha256:… [AS stage]
# The digest is asked of the project's Docker Hub mirror (so Docker Hub, through it), for the tag's multi-arch index.
#
#   deploy/bump-base-images.sh            rewrite the pins, then build, test and commit as for any change
#   deploy/bump-base-images.sh --check    print what would change and exit 1 if anything would
set -euo pipefail
cd "$(dirname "$0")/.."
. deploy/config.sh  # 13:19:2a (from the repository root)
config_need DMA_GCP_PROJECT
P=$DMA_GCP_PROJECT
R=${DMA_GCP_REGION:-us-central1}
ACCOUNT=${DMA_GCP_ACCOUNT:-${DMA_DEFAULT_GCP_ACCOUNT:-}}
CHECK=; [ "${1:-}" = --check ] && CHECK=1
TOKEN=$(gcloud --account="$ACCOUNT" auth print-access-token)
ACCEPT="application/vnd.oci.image.index.v1+json, application/vnd.docker.distribution.manifest.list.v2+json"

digest() { # library/rust 1.98-bookworm -> sha256:…
  curl -fsSI -H "Authorization: Bearer $TOKEN" -H "Accept: $ACCEPT" \
    "https://$R-docker.pkg.dev/v2/$P/dockerhub/$1/manifests/$2" | tr -d '\r' |
    awk 'tolower($1)=="docker-content-digest:" {print $2}'
}

changed=0
for f in Dockerfile deploy/*.Dockerfile; do
  tag=
  while IFS= read -r line; do
    if [[ $line =~ ^#\ ([a-z0-9._/-]+):([A-Za-z0-9._-]+)$ ]]; then
      tag="${BASH_REMATCH[1]}:${BASH_REMATCH[2]}"; continue
    fi
    if [ -n "$tag" ] && [[ $line =~ \$\{MIRROR\}/((library/)?[a-z0-9._/-]+)@(sha256:[0-9a-f]{64}) ]]; then
      repo=${BASH_REMATCH[1]}; old=${BASH_REMATCH[3]}
      new=$(digest "$repo" "${tag#*:}")
      [ -n "$new" ] || { echo "$f: no digest for $tag" >&2; exit 1; }
      if [ "$new" != "$old" ]; then
        echo "$f: $tag $old -> $new"; changed=1
        if [ -z "$CHECK" ]; then sed -i.bak "s|$repo@$old|$repo@$new|" "$f"; rm -f "$f.bak"; fi
      else
        echo "$f: $tag unchanged"
      fi
    fi
    tag=
  done <"$f"
done
[ -z "$CHECK" ] || exit "$changed"
