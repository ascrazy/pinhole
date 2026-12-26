#!/usr/bin/env bash
# Builds the gallery as a web page in phone/target/gallery, with the script that comes with Rune.
# Takes the options of that script, such as --dev --watch.
set -euo pipefail
cd "$(dirname "$0")/.."
rune=$(cargo metadata --format-version 1 --locked | python3 -c '
import json, pathlib, sys
packages = json.load(sys.stdin)["packages"]
print(next(pathlib.Path(p["manifest_path"]).parents[2] for p in packages if p["name"] == "rune"))')
# This tool has to match the library exactly.
version=$(sed -n '/^name = "wasm-bindgen"$/{n;s/version = "\(.*\)"/\1/p}' Cargo.lock)
tools=$PWD/target/tools
if [ "$("$tools/bin/wasm-bindgen" --version 2>/dev/null)" != "wasm-bindgen $version" ]; then
    cargo install wasm-bindgen-cli --version "$version" --locked --root "$tools"
fi
PATH="$tools/bin:$PATH" exec "$rune/scripts/web-build.sh" pinhole-gallery --out target/gallery "$@"
