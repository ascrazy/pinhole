#!/usr/bin/env bash
# For GitHub's machines: installs the tools of phone/mise.toml, and picks the parts of the Android SDK
# that README.md names. That machine has many versions, and the build would take the newest.
set -euo pipefail
cd "$(dirname "$0")/../phone"
../scripts/install-mise.sh
mise install --yes
mise exec -- rustup target add aarch64-linux-android

all=$ANDROID_HOME
ours=$HOME/android-sdk
for part in platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865; do
    [ -d "$all/$part" ] || { echo "The Android SDK here has no $part." >&2; exit 1; }
    mkdir -p "$ours/$(dirname "$part")"
    ln -sfn "$all/$part" "$ours/$part"
done
ln -sfn "$all/platform-tools" "$ours/platform-tools"
echo "ANDROID_HOME=$ours" >>"$GITHUB_ENV"
