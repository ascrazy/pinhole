#!/usr/bin/env bash
# Builds the phone app and offers it at <backend>/app/, where the phone's updater finds it.
set -euo pipefail
cd "$(dirname "$0")/../phone"
key=~/.config/osm-companion/android.keystore
apps=~/.local/share/osm-companion/app
if [ ! -f "$key" ]; then
    echo "Missing $key. Android only installs updates signed with the same key." >&2
    exit 1
fi
if [ -n "$(git status --porcelain -- . ../api)" ]; then
    echo "Commit first: the version number counts commits." >&2
    exit 1
fi
code=$(git rev-list --count HEAD)
version="0.1.$code"
mkdir -p target/publish
sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$code\"/" \
    -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$version\"/" \
    AndroidManifest.xml > target/publish/AndroidManifest.xml

ndk=$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)
# The key that Android's tools make for development. Its password is no secret.
ANDROID_NDK_LATEST_HOME=$ndk RUNE_ANDROID_STORE_PASS=android \
    rune android build --abi arm64-v8a --release \
    --android-manifest target/publish/AndroidManifest.xml \
    --keystore "$key" --key-alias androiddebugkey

install -d -m 700 "$apps"
install -m 600 target/android/osm-companion-phone/osm-companion-phone-arm64-v8a.apk "$apps/new"
mv "$apps/new" "$apps/osm-companion-$version.apk"
# Keep the last three.
ls "$apps"/osm-companion-*.apk | sort -V | head -n -3 | xargs -r rm --
echo "Published $version for $OSM_COMPANION_SERVER"
