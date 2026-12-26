#!/bin/bash
# Implements 13:14:7n — a film VM's startup script, on Container-Optimized OS: one ticketed try of `dma-film work` in
# the film image (13:14:7j), then the VM deletes itself (its account may delete only dma-film-* VMs); if it cannot, it
# powers off and the server's sweep deletes it. Compute Engine's maximum run duration is the last resort. Nothing here
# prints the ticket or the ElevenLabs key: they go from the metadata server and Secret Manager into the environment
# of the worker's container by name only.
set -u
MD=http://metadata.google.internal/computeMetadata/v1
md() { curl -fsS -H Metadata-Flavor:Google "$MD/$1"; }
say() { echo "dma-film-vm: $*"; }
token() { md instance/service-accounts/default/token | sed -n 's/.*"access_token" *: *"\([^"]*\)".*/\1/p'; }
NAME=$(md instance/name)
ZONE=$(md instance/zone)
ZONE=${ZONE##*/}
PROJECT=$(md project/project-id)
since() { echo $(( $(date +%s) - START )); }
START=$(date +%s)
say "up $(cut -d' ' -f1 /proc/uptime) s after boot"

bye() {
  say "try over after $(since) s; deleting $NAME"
  local i
  for i in 1 2 3 4 5; do
    if curl -fsS -o /dev/null -X DELETE -H "Authorization: Bearer $(token)" \
      "https://compute.googleapis.com/compute/v1/projects/$PROJECT/zones/$ZONE/instances/$NAME"; then
      sleep 300
    fi
    sleep 10
  done
  say "could not delete $NAME; powering off for the sweep"
  poweroff
}
trap bye EXIT

# One try a VM: a restart (none is expected) does not draw the date twice.
[ -e /var/lib/dma-film-ran ] && exit 0
touch /var/lib/dma-film-ran

DMA_FILM_TICKET=$(md instance/attributes/dma-film-ticket) || exit 1
DMA_FILM_KIND=$(md instance/attributes/dma-film-kind) || exit 1
DMA_SERVER_URL=$(md instance/attributes/dma-server-url) || exit 1
IMAGE=$(md instance/attributes/dma-film-image) || exit 1
SECRET=$(md instance/attributes/dma-film-secret 2>/dev/null || true)
export DMA_FILM_TICKET DMA_FILM_KIND DMA_SERVER_URL

# The root file system is read-only; docker's login lives under /var.
export HOME=/var/lib/dma-film-home
mkdir -p "$HOME"
if ! docker image inspect "$IMAGE" >/dev/null 2>&1; then
  token | docker login -u oauth2accesstoken --password-stdin "https://${IMAGE%%/*}" >/dev/null 2>&1 ||
    say "registry login failed"
  docker pull -q "$IMAGE" >/dev/null || { say "pull failed"; exit 1; }
  say "image pulled at $(since) s"
fi

ENV=(-e DMA_FILM_TICKET -e DMA_FILM_KIND -e DMA_SERVER_URL)
if [ -n "$SECRET" ]; then
  ELEVENLABS_API_KEY=$(curl -fsS -H "Authorization: Bearer $(token)" "https://secretmanager.googleapis.com/v1/$SECRET:access" |
    sed -n 's/.*"data" *: *"\([^"]*\)".*/\1/p' | base64 -d 2>/dev/null)
  if [ -n "$ELEVENLABS_API_KEY" ]; then
    export ELEVENLABS_API_KEY
    ENV+=(-e ELEVENLABS_API_KEY)
  else
    say "the ElevenLabs key could not be read"
  fi
fi

say "worker starting at $(since) s"
docker run --rm --network=host --name=dma-film "${ENV[@]}" "$IMAGE"
say "worker exited with $? at $(since) s"
