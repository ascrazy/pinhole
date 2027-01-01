#!/usr/bin/env bash
# Builds Pinhole AI for Cloudflare Workers, and puts it into a folder as one file. GitHub attaches that to a release.
# Needs `npm ci` in worker/.
set -euo pipefail
to=$(realpath -m "${1:?"usage: deploy/build-worker.sh <folder>"}")
cd "$(dirname "$0")/../worker"
# Counts commits, so it needs the whole history. The backend of the same release has this version too.
PINHOLE_VERSION=0.2.$(git rev-list --count HEAD)
export PINHOLE_VERSION
# That would build it for trying out.
unset PINHOLE_WORLD
npm run build
mkdir -p "$to"
tar -czf "$to/worker.tar.gz" .cloudflare/output
