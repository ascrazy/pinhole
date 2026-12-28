#!/usr/bin/env bash
# Runs a backend as an app on Fly.io, which offers the phone app at /app/. The folder has the files of
# build.sh, pinhole.toml, fly.toml and one signed APK. Needs FLY_API_TOKEN, flyctl and crane, but no Docker.
# PINHOLE_URL is the address that people use, if it is not the one from Fly.io.
set -euo pipefail
usage="usage: upload.sh <app> <folder>"
app=${1:?"$usage"}
from=${2:?"$usage"}
: "${FLY_API_TOKEN:?is missing}"
url=${PINHOLE_URL:-https://$app.fly.dev}
version=$(jq -er .version "$from/release.json")
apk=$(ls "$from"/pinhole-*.apk)
if [ ! -f "$apk" ] || [[ $apk == *-unsigned.apk ]]; then
    echo "There must be one signed app in $from." >&2
    exit 1
fi

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/server" "$work/phone/app"
install -m 755 "$from/pinhole" "$work/server/pinhole"
install -m 644 "$from/pinhole.toml" "$work/server/pinhole.toml"
echo "public_url = \"$url\"" >>"$work/server/pinhole.toml"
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
crane append --base "$(jq -er .base "$from/release.json")" \
    --new_layer "$work/phone.tar.gz,$work/server.tar.gz" --new_tag "$image"

# One machine, because the database is on its disk.
flyctl deploy --app "$app" --config "$from/fly.toml" --image "$image" --ha=false --yes
# This also starts the service if it was asleep. A new address takes a moment to work.
page=$(curl -fsS --retry 20 --retry-delay 3 --retry-all-errors "$url/app/")
if [[ $page != *"/${apk##*/}\""* ]]; then
    echo "The service runs, but does not offer ${apk##*/}." >&2
    exit 1
fi
echo "Running $version, with the app $(basename "$apk" .apk)"
