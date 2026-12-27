#!/usr/bin/env bash
# Runs Clippy on the phone app as Android sees it. Other checks compile it for this computer, and skip
# what is only for Android. Needs the NDK that README.md names. Takes more arguments for Cargo.
set -euo pipefail
cd "$(dirname "$0")/../phone"
tools=$ANDROID_HOME/ndk/29.0.14206865/toolchains/llvm/prebuilt/$(uname -s | tr '[:upper:]' '[:lower:]')-x86_64/bin
[ -d "$tools" ] || { echo "There is no $tools." >&2; exit 1; }
# Some dependencies contain C. 29 is minSdkVersion in AndroidManifest.xml.
export CC_aarch64_linux_android=$tools/aarch64-linux-android29-clang
export AR_aarch64_linux_android=$tools/llvm-ar
cargo clippy "$@" --lib --locked --target aarch64-linux-android -- --deny warnings
