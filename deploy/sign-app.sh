#!/usr/bin/env bash
# Signs an app from build-app.sh. Android only installs an update that has the same signature as the
# app before. Needs Java, and the Android SDK in ANDROID_HOME.
set -euo pipefail
usage="usage: sign-app.sh <unsigned APK> <signed APK>"
unsigned=${1:?"$usage"}
signed=${2:?"$usage"}
key=~/.config/osm-companion/android.keystore
if [ ! -f "$key" ]; then
    echo "Missing $key. See \"The phone app\" in README.md." >&2
    exit 1
fi
signer=$(ls -d "$ANDROID_HOME"/build-tools/*/apksigner | sort -V | tail -1)
# The password is no secret: it is the one that Android's tools use for development.
# Without v4, which only adb uses, and which would leave another file.
"$signer" sign --ks "$key" --ks-pass pass:android --ks-key-alias androiddebugkey \
    --v4-signing-enabled false --out "$signed.new" "$unsigned"
mv "$signed.new" "$signed"
