#!/usr/bin/env bash
# The app's version: how many commits there were when the app last changed. If only the server
# changes, the version stays, and nobody has to install the app again.
set -euo pipefail
cd "$(dirname "$0")/.."
commit=$(git log -1 --first-parent --format=%H -- phone api scripts/build-app.sh scripts/app-version.sh)
echo "0.1.$(git rev-list --count "$commit")"
