#!/usr/bin/env bash
# Builds, signs and uploads everything on this computer, without a release on GitHub. Production gets
# its releases by itself, so this is for temporary apps and for the first time. See README.md.
set -euo pipefail
cd "$(dirname "$0")/../.."
app=${1:?"usage: deploy/fly/deploy.sh <app>"}
: "${FLY_API_TOKEN:?is missing}"
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
deploy/fly/build.sh "$folder"
install -m 644 deploy/fly/pinhole.toml deploy/fly/fly.toml "$folder/"
# The Android tools are in the settings of that folder.
(
    cd phone
    unsigned=$(mise exec -- env PINHOLE_SERVER="${PINHOLE_URL:-https://$app.fly.dev}" ../deploy/build-app.sh)
    mise exec -- ../deploy/sign-app.sh "$unsigned" "$folder/$(basename "$unsigned" -unsigned.apk).apk"
)
deploy/fly/upload.sh "$app" "$folder"
