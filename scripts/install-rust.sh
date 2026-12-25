#!/usr/bin/env bash
# For GitHub's machines, which have rustup: installs the version of Rust in mise.toml, without the
# other tools there.
set -euo pipefail
cd "$(dirname "$0")/.."
version=$(sed -nE 's/^rust = \{ version = "([^"]+)".*/\1/p' mise.toml)
[ -n "$version" ] || { echo "Found no version of Rust in mise.toml." >&2; exit 1; }
rustup toolchain install "$version" --profile minimal --component clippy,rustfmt
echo "RUSTUP_TOOLCHAIN=$version" >>"$GITHUB_ENV"
