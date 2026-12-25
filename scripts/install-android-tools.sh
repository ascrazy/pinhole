#!/usr/bin/env bash
# For GitHub's machines: installs the tools of phone/mise.toml, and picks the parts of the Android SDK
# that README.md names. That machine has many versions, and the build would take the newest.
set -euo pipefail
cd "$(dirname "$0")/../phone"
mise=2026.12.18
mise_sha256=a893a2fe6f59886986587b6aaa982cd0d7f978eba68b30a5e0959ad564183438
curl -fsSL -o /tmp/mise "https://github.com/jdx/mise/releases/download/v$mise/mise-v$mise-linux-x64"
echo "$mise_sha256  /tmp/mise" | sha256sum --check
sudo install -m 755 /tmp/mise /usr/local/bin/mise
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
