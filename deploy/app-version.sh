#!/usr/bin/env bash
# Prints the last part of the phone app's version: how many commits there were when the app last changed.
# If only the backend or the gallery changes, the app keeps its version, so nobody has to update.
#
# Only a commit that main itself was at gets such a number. Anything else, such as a branch, gets the
# number of the main that it started from, with a mark: 412-dev.1a2b3c4d. So it never has the version of
# a release, and Android installs the next release with a newer app over it.
set -euo pipefail
cd "$(dirname "$0")/.."
parts=(app ':!app/gallery' protocol deploy/build-app.sh)
# Where all that was until the end of 2026. A branch from before needs it to find its version.
parts+=(phone ':!phone/gallery' ai core)
changed() { git log -1 --first-parent --abbrev=8 --format="$1" "$2" -- "${parts[@]}"; }

head=$(git rev-parse HEAD)
main=$(git rev-list --first-parent origin/main)
if [[ $main == *"$head"* ]]; then
    git rev-list --count "$(changed %H HEAD)"
else
    base=$(git merge-base origin/main HEAD)
    echo "$(git rev-list --count "$(changed %H "$base")")-dev.$(changed %h HEAD)"
fi
