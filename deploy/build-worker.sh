#!/usr/bin/env bash
# Builds what runs on Cloudflare Workers, and puts it into a folder as a file each: Pinhole AI as worker.tar.gz, and
# the landing page with the download of the app as site.tar.gz. GitHub attaches them to a release. Needs `npm ci` in
# worker/ and in site/worker/.
set -euo pipefail
to=$(realpath -m "${1:?"usage: deploy/build-worker.sh <folder>"}")
cd "$(dirname "$0")/.."
# Counts commits, so it needs the whole history. The backend of the same release has this version too.
PINHOLE_VERSION=0.2.$(git rev-list --count HEAD)
export PINHOLE_VERSION
# These would build it for trying out.
unset PINHOLE_WORLD PINHOLE_SITE_TRIAL
mkdir -p "$to"
build() {
    (cd "$1" && npm run build && tar -czf "$to/$2" .cloudflare/output)
}
build worker worker.tar.gz
build site/worker site.tar.gz
