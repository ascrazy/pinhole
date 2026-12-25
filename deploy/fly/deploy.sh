#!/usr/bin/env bash
# Builds the backend and the phone app from the same commit, and runs them as an app on Fly.io, which
# offers the phone app at /app/. Needs FLY_API_TOKEN, but no Docker.
set -euo pipefail
cd "$(dirname "$0")/../.."
app=${1:?"usage: deploy/fly/deploy.sh <app>"}
: "${FLY_API_TOKEN:?is missing}"
# Debian 13 with little more than the C library and certificates, for amd64.
base=gcr.io/distroless/cc-debian13@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a

# Counts commits, so it needs the whole history.
PINHOLE_VERSION=0.1.$(git rev-list --count HEAD)
export PINHOLE_VERSION
cargo build --release --locked
# The Android tools are in the settings of that folder.
apk=$(cd phone && mise exec -- env OSM_COMPANION_SERVER="https://$app.fly.dev" ../deploy/build-app.sh)

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/server" "$work/phone/app"
install -m 755 target/release/osm-companion "$work/server/pinhole"
install -m 644 deploy/fly/pinhole.toml "$work/server/pinhole.toml"
echo "public_url = \"https://$app.fly.dev\"" >>"$work/server/pinhole.toml"
install -m 644 "$apk" "$work/phone/app/"
# A layer each, so that an unchanged phone app is not uploaded again.
for layer in server phone; do
    tar -C "$work/$layer" --owner=0 --group=0 --numeric-owner --sort=name --mtime=@0 \
        -cf - . | gzip -n >"$work/$layer.tar.gz"
done
image=registry.fly.io/$app:$(cat "$work"/*.tar.gz | sha256sum | cut -c 1-16)

# The login is only for this run.
export DOCKER_CONFIG=$work/docker
printf %s "$FLY_API_TOKEN" | crane auth login registry.fly.io --username x --password-stdin
crane append --base "$base" --new_layer "$work/phone.tar.gz,$work/server.tar.gz" --new_tag "$image"

# One machine, because the database is on its disk.
flyctl deploy --app "$app" --config deploy/fly/fly.toml --image "$image" --ha=false --yes
# This also starts the service if it was asleep. A new address takes a moment to work.
page=$(curl -fsS --retry 20 --retry-delay 3 --retry-all-errors "https://$app.fly.dev/app/")
if [[ $page != *"/${apk##*/}\""* ]]; then
    echo "The service runs, but does not offer ${apk##*/}." >&2
    exit 1
fi
echo "Running $PINHOLE_VERSION ($(git rev-parse --short HEAD)), with the app $(basename "$apk" .apk)"
