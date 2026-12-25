#!/usr/bin/env bash
# Builds the phone app and offers it at <backend>/app/ of the service on this computer, where the
# phone's updater finds it.
set -euo pipefail
apps=~/.local/share/osm-companion/app
apk=$("$(dirname "$0")/build-app.sh")
install -d -m 700 "$apps"
install -m 600 "$apk" "$apps/new"
mv "$apps/new" "$apps/$(basename "$apk")"
# Keep the last three.
ls "$apps"/osm-companion-*.apk | sort -V | head -n -3 | xargs -r rm --
echo "Published $(basename "$apk" .apk) for $OSM_COMPANION_SERVER"
