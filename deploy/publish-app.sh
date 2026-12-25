#!/usr/bin/env bash
# Builds the phone app and offers it at <backend>/app/ of the service on this computer, where the
# phone's updater finds it.
set -euo pipefail
here=$(dirname "$0")
apps=~/.local/share/osm-companion/app
unsigned=$("$here/build-app.sh")
apk=$apps/$(basename "$unsigned" -unsigned.apk).apk
install -d -m 700 "$apps"
"$here/sign-app.sh" "$unsigned" "$apk"
# Keep the last three.
ls "$apps"/osm-companion-*.apk | sort -V | head -n -3 | xargs -r rm --
echo "Published $(basename "$apk" .apk) for $OSM_COMPANION_SERVER"
