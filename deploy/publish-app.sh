#!/usr/bin/env bash
# Builds the phone app and offers it at <backend>/app/ of the service on this computer, where the
# phone's updater finds it.
set -euo pipefail
here=$(dirname "$0")
apps=~/.local/share/pinhole/app
unsigned=$("$here/build-app.sh")
apk=$apps/$(basename "$unsigned" -unsigned.apk).apk
install -d -m 700 "$apps"
"$here/sign-app.sh" "$unsigned" "$apk"
# Keep the last three. Apps from branches can share a number, so this goes by time.
ls -t "$apps"/pinhole-*.apk | tail -n +4 | xargs -r rm --
echo "Published $(basename "$apk" .apk) for $PINHOLE_SERVER"
