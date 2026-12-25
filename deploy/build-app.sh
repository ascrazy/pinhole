#!/usr/bin/env bash
# Builds the phone app for the server in OSM_COMPANION_SERVER, and prints where the APK is. Needs the
# tools of phone/mise.toml.
#
# The version counts commits up to the last change of the app. If only the server changes, the app
# keeps its version and is not built again, so nobody has to update.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${OSM_COMPANION_SERVER:?is missing}"
key=~/.config/osm-companion/android.keystore
parts=(phone api deploy/build-app.sh)
if [ ! -f "$key" ]; then
    echo "Missing $key. Android only installs updates signed with the same key." >&2
    exit 1
fi
if [ -n "$(git status --porcelain -- "${parts[@]}")" ]; then
    echo "Commit first: the version number counts commits." >&2
    exit 1
fi
code=$(git rev-list --count "$(git log -1 --first-parent --format=%H -- "${parts[@]}")")
version=0.1.$code
folder=$PWD/phone/target/publish/$(printf %s "$OSM_COMPANION_SERVER" | sha256sum | cut -c 1-12)
apk=$folder/osm-companion-$version.apk
if [ -f "$apk" ]; then
    echo "$apk"
    exit
fi
mkdir -p "$folder"
sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$code\"/" \
    -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$version\"/" \
    phone/AndroidManifest.xml >"$folder/AndroidManifest.xml"

ndk=$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)
# Everyone may download the app, so it must not name the folders of this computer. The password of
# the key is no secret: it is the one that Android's tools use for development.
(
    cd phone
    PINHOLE_APP_VERSION=$version RUSTFLAGS="--remap-path-prefix=$HOME=/build" \
        ANDROID_NDK_LATEST_HOME=$ndk RUNE_ANDROID_STORE_PASS=android \
        rune android build --abi arm64-v8a --release --android-manifest "$folder/AndroidManifest.xml" \
        --keystore "$key" --key-alias androiddebugkey
) >&2

built=phone/target/android/osm-companion-phone/osm-companion-phone-arm64-v8a.apk
inside=$(mktemp -d)
trap 'rm -rf "$inside"' EXIT
unzip -q "$built" -d "$inside"
for secret in "$HOME" "${OSM_COMPANION_TOKEN:-}"; do
    if [ -n "$secret" ] && grep -rqaF -- "$secret" "$inside"; then
        echo "The app contains something private: a folder of this computer or the server's token." >&2
        exit 1
    fi
done
install -m 644 "$built" "$apk.new"
mv "$apk.new" "$apk"
echo "$apk"
