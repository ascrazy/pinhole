#!/usr/bin/env bash
# Puts the newest release on Fly.io, if it is not there yet. A timer starts this every minute, in a
# clone that is only for this. Needs FLY_APP and FLY_API_TOKEN, and keeps notes in STATE_DIRECTORY.
# See "Releases" in README.md.
set -euo pipefail

# Shows on GitHub how it went. Deploying also works without that.
report() {
    if [ "$1" = start ]; then
        deployment=$(gh api "repos/{owner}/{repo}/deployments" -f ref="$tag" -f environment=production \
            -F auto_merge=false -F 'required_contexts[]' --jq .id) || deployment=
    elif [ -n "$deployment" ]; then
        gh api "repos/{owner}/{repo}/deployments/$deployment/statuses" -f state="$1" >/dev/null || true
    fi
}

deploy() {
    # The database only moves forward, so older code must not come back.
    if [ -n "$deployed" ] && ! git merge-base --is-ancestor "$deployed" "$tag"; then
        echo "$tag does not contain $deployed, which is running."
        return 1
    fi
    # The service also makes a copy before it changes the schema, but on the same disk.
    if [ -n "$deployed" ] && ! git diff --quiet "$deployed" "$tag" -- migrations; then
        local volume
        volume=$(mise exec -- flyctl volumes list --app "$FLY_APP" --json | jq -er '.[0].id') &&
            mise exec -- flyctl volumes snapshots create "$volume" --app "$FLY_APP" || return 1
    fi
    # A new version of Rust comes without it.
    (cd phone && mise exec -- rustup target add aarch64-linux-android) &&
        mise exec -- deploy/fly/deploy.sh "$FLY_APP"
}

main() {
    : "${FLY_APP:?is missing}" "${FLY_API_TOKEN:?is missing}" "${STATE_DIRECTORY:?is missing}"
    cd "$(dirname "$0")/../.."
    export MISE_TRUSTED_CONFIG_PATHS=$PWD MISE_YES=1
    git fetch --quiet --force --tags origin main || { echo "Cannot reach GitHub."; return; }
    # Publishing a release makes its tag.
    tag=$(git for-each-ref --merged=origin/main --sort=-version:refname --count=1 \
        --format='%(refname:short)' 'refs/tags/v*')
    deployed=$(cat "$STATE_DIRECTORY/deployed" 2>/dev/null || true)
    if [ -z "$tag" ] || [ "$tag" = "$deployed" ]; then return; fi

    # The network can fail, but a mistake in the code does not go away.
    local tries=$STATE_DIRECTORY/tries-$tag
    if [ "$(wc -l 2>/dev/null <"$tries" || echo 0)" -ge 3 ]; then return; fi
    date >>"$tries"
    echo "Deploying $tag"
    git checkout --quiet --force --detach "$tag"
    report start
    report in_progress
    if deploy; then
        echo "$tag" >"$STATE_DIRECTORY/deployed"
        rm -f "$STATE_DIRECTORY"/tries-*
        report success
        echo "Deployed $tag"
        return
    fi
    report failure
    echo "Could not deploy $tag, try $(wc -l <"$tries") of 3."
    if [ "$(wc -l <"$tries")" -ge 3 ]; then
        notify-send --urgency=critical "Pinhole $tag was not deployed" \
            "journalctl --user -u pinhole-deploy says why." || true
    fi
    return 1
}

# All of it is read before the checkout replaces this file.
main
exit
