#!/usr/bin/env bash
# Prints the number of the phone app's version: how many commits there were when the app last changed.
# If only the backend or the gallery changes, the app keeps its version, so nobody has to update.
set -euo pipefail
cd "$(dirname "$0")/.."
parts=(phone ':!phone/gallery' api rules deploy/build-app.sh)
git rev-list --count "$(git log -1 --first-parent --format=%H -- "${parts[@]}")"
