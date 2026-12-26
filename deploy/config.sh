# Implements 13:19:2, 13:19:2a — the deploy scripts' settings, sourced by deploy.sh, build.sh, ops.sh, house.sh,
# vm-sweeper.sh, vm.sh, bump-base-images.sh and the sign-up harness. The reference deployment's own values (project,
# emails, human ids, personal agents, Modal URLs) are in deploy/prod.env, which fills only what the environment leaves
# unset; a self-hoster sets their own in the environment (see .env.example) and has no prod.env. Written for bash 3.2.
CONFIG_DIR=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
# shellcheck disable=SC1091
[ -f "$CONFIG_DIR/prod.env" ] && . "$CONFIG_DIR/prod.env"
: "${DMA_GCP_REGION:=us-central1}"

# Stops with one message naming every variable in "$@" that is unset or empty.
config_need() {
  local v missing=
  for v in "$@"; do [ -n "${!v:-}" ] || missing="$missing $v"; done
  [ -z "$missing" ] && return 0
  {
    echo "missing:$missing (Bible 13:19:2a)."
    echo "Set your own values in the environment (every deploy variable is described in .env.example), e.g."
    echo "  DMA_GCP_PROJECT=my-project DMA_PUBLIC_ORIGIN=https://dates.example.org deploy/deploy.sh"
    echo "The reference deployment keeps its values in deploy/prod.env, which this checkout does not have."
  } >&2
  exit 2
}

# The gcloud account: DMA_GCP_ACCOUNT when set (even empty, for gcloud's own), else prod.env's default, else none.
config_account() {
  echo "${DMA_GCP_ACCOUNT-${DMA_DEFAULT_GCP_ACCOUNT:-}}"
}
