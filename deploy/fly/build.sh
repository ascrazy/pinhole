#!/usr/bin/env bash
# Builds the backend, and puts it into a folder with everything that upload.sh needs besides the phone
# app. GitHub attaches these files to a release.
set -euo pipefail
to=$(realpath -m "${1:?"usage: deploy/fly/build.sh <folder>"}")
cd "$(dirname "$0")/../.."
# Debian 13 with little more than the C library and certificates, for amd64.
base=gcr.io/distroless/cc-debian13@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a

# Counts commits, so it needs the whole history.
PINHOLE_VERSION=0.1.$(git rev-list --count HEAD)
export PINHOLE_VERSION
cargo build --release --locked

mkdir -p "$to"
install -m 755 target/release/osm-companion "$to/pinhole"
install -m 644 deploy/fly/pinhole.toml deploy/fly/fly.toml "$to/"
# The schema is how many migrations there are. The last one says too little, because one with an earlier
# time can arrive after it.
jq -n --arg version "$PINHOLE_VERSION" --arg commit "$(git rev-parse HEAD)" --arg base "$base" \
    --arg schema "$(ls migrations | wc -l)" \
    '{version: $version, commit: $commit, schema: $schema, base: $base}' >"$to/release.json"
