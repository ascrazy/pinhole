#!/usr/bin/env bash
# Builds the phone app for the server in PINHOLE_SERVER, and prints where the APK is. Pinhole AI can be
# at another address, in PINHOLE_AI. Android does not install the app before sign-app.sh has signed it.
# Needs the tools of app/mise.toml.
#
# A version that is there already is not built again. If the address of the real server changes, change
# something here as well: otherwise the app keeps its version, and phones do not get the update. Set
# the new address on GitHub before that is merged, because the release is built with it.
# Last time: Pinhole AI from Fly.io to Cloudflare Workers, in the release after 0.2.164.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${PINHOLE_SERVER:?is missing}"
# GitHub gives us an empty one if it is not set.
export PINHOLE_AI=${PINHOLE_AI:-$PINHOLE_SERVER}
# The gallery is not in the app.
if [ -n "$(git status --porcelain -- app ':!app/gallery' protocol deploy/build-app.sh)" ]; then
    echo "Commit first: the version number counts commits." >&2
    exit 1
fi
in_manifest() { sed -n "s/.*android:$1=\"\([^\"]*\)\".*/\1/p" app/AndroidManifest.xml; }
# Android compares only this number, which has no mark for a branch.
code=$(in_manifest versionCode)
version=$(in_manifest versionName)
# The commit of a release has its version in the file, see release-commit.sh. Others have a placeholder.
if [ "$code" = 1 ]; then
    version=$(deploy/app-version.sh)
    code=${version%%-*}
    version=0.2.$version
fi
folder=$PWD/app/target/publish/$(printf %s "$PINHOLE_SERVER $PINHOLE_AI" | sha256sum | cut -c 1-12)
apk=$folder/pinhole-$version-unsigned.apk
if [ -f "$apk" ]; then
    echo "$apk"
    exit
fi
mkdir -p "$folder"
sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$code\"/" \
    -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"$version\"/" \
    app/AndroidManifest.xml >"$folder/AndroidManifest.xml"

ndk=$(ls -d "$ANDROID_HOME"/ndk/* | sort -V | tail -1)
# Everyone may download the app, so it must not name the folders of this computer.
# The names of its functions are left out. They stay in app/target/aarch64-linux-android/release.
(
    cd app
    PINHOLE_APP_VERSION=$version PINHOLE_REVISION=$(git rev-parse HEAD) RUSTFLAGS="--remap-path-prefix=$HOME=/build" \
        ANDROID_NDK_LATEST_HOME=$ndk \
        rune android build --abi arm64-v8a --release --strip symbols --android-manifest "$folder/AndroidManifest.xml"
) >&2

# Rune also signs it, with a key that it made up. This is its last step before.
built=app/target/android/pinhole-phone/work/aligned-arm64-v8a.apk
inside=$(mktemp -d)
trap 'rm -rf "$inside"' EXIT
unzip -q "$built" -d "$inside"
if grep -rqaF -- "$HOME" "$inside"; then
    echo "The app contains something private: a folder of this computer." >&2
    exit 1
fi
install -m 644 "$built" "$apk.new"
mv "$apk.new" "$apk"
echo "$apk"
