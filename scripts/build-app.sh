#!/usr/bin/env bash
# Builds the phone app and prints the path of the APK. Run it with the tools of phone/mise.toml, and
# with OSM_COMPANION_SERVER. Further options go to Rune, for example a signing key.
set -euo pipefail
cd "$(dirname "$0")/../phone"
version=$(../scripts/app-version.sh)
code=${version##*.}
work=${CARGO_TARGET_DIR:-target}/publish
mkdir -p "$work"
sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$code\"/" \
    -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$version\"/" \
    AndroidManifest.xml >"$work/AndroidManifest.xml"
ndk=$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)
ANDROID_NDK_LATEST_HOME=$ndk rune android build --abi arm64-v8a --release \
    --android-manifest "$work/AndroidManifest.xml" "$@" >&2
realpath target/android/osm-companion-phone/osm-companion-phone-arm64-v8a.apk
