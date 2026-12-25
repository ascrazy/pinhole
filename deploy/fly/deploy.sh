#!/usr/bin/env bash
# Builds the backend and runs it as an app on Fly.io. Needs FLY_API_TOKEN, but no Docker.
set -euo pipefail
cd "$(dirname "$0")/../.."
app=${1:?"usage: deploy/fly/deploy.sh <app>"}
: "${FLY_API_TOKEN:?is missing}"
# Debian 13 with little more than the C library and certificates, for amd64.
base=gcr.io/distroless/cc-debian13@sha256:d3060f1f46d2e4b2e11b5dfc1244df4402ec9f3e3cc2ecca5eae6bd1ee76890a

cargo build --release --locked
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
install -m 755 target/release/osm-companion "$work/pinhole"
install -m 644 deploy/fly/pinhole.toml "$work/pinhole.toml"
tar -C "$work" --owner=0 --group=0 --numeric-owner --sort=name --mtime=@0 \
    -czf "$work/files.tar.gz" pinhole pinhole.toml
image=registry.fly.io/$app:$(sha256sum "$work/files.tar.gz" | cut -c 1-16)

# The login is only for this run.
export DOCKER_CONFIG=$work/docker
printf %s "$FLY_API_TOKEN" | crane auth login registry.fly.io --username x --password-stdin
crane append --base "$base" --new_layer "$work/files.tar.gz" --new_tag "$image"

# One machine, because the database is on its disk.
flyctl deploy --app "$app" --config deploy/fly/fly.toml --image "$image" --ha=false --yes
