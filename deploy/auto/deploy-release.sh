#!/usr/bin/env bash
# Finishes the newest release on GitHub and puts it on Cloudflare and Fly.io. A timer starts this every minute.
#
# GitHub builds a release as a draft, with an app that is not signed. This signs it, publishes the
# release, and then deploys what was published. It only handles files: nothing in a release runs on
# this computer. Needs FLY_APP, FLY_API_TOKEN, GH_REPO and what upload-worker.sh needs, and keeps notes in
# STATE_DIRECTORY.
# See "Releases" in README.md.
set -euo pipefail

# Whether one commit comes after another, or is the same: identical, ahead, behind or diverged.
compare() { gh api "repos/{owner}/{repo}/compare/$1...$2" --jq .status; }

finish() {
    local unsigned signed
    # A workflow on a branch could make a draft as well.
    case $(compare main "$(jq -r .commit "$work/release.json")") in
        identical | behind) ;;
        *) echo "$tag was not made from main."; return 1 ;;
    esac
    # It is missing if an earlier try got this far.
    unsigned=$(gh release view "$tag" --json assets \
        --jq '.assets[].name | select(endswith("-unsigned.apk"))') || return 1
    if [ -n "$unsigned" ]; then
        signed=${unsigned%-unsigned.apk}.apk
        gh release download "$tag" --dir "$work/unsigned" --pattern "$unsigned" &&
            "$here/sign-app.sh" "$work/unsigned/$unsigned" "$work/$signed" &&
            gh release upload "$tag" "$work/$signed" --clobber &&
            gh release delete-asset "$tag" "$unsigned" --yes || return 1
    fi
    gh release edit "$tag" --draft=false >/dev/null && echo "Published $tag"
}

deploy() {
    local commit schema volume file
    gh release download "$tag" --dir "$work/release" || return 1
    commit=$(jq -er .commit "$work/release/release.json") &&
        schema=$(jq -er .schema "$work/release/release.json") || return 1
    # How the service runs is nothing to download with a release, so it comes from the same commit.
    for file in pinhole.toml fly.toml; do
        gh api -H "Accept: application/vnd.github.raw+json" \
            "repos/{owner}/{repo}/contents/deploy/fly/$file?ref=$commit" >"$work/release/$file" || return 1
    done
    if [ -f "$deployed" ]; then
        # The database only moves forward, so older code must not come back.
        if [ "$(compare "$(jq -r .commit "$deployed")" "$commit")" != ahead ]; then
            echo "$tag does not contain $(jq -r .version "$deployed"), which is running."
            return 1
        fi
        # The service also makes a copy before it changes the schema, but on the same disk.
        if [ "$schema" != "$(jq -r .schema "$deployed")" ]; then
            volume=$(flyctl volumes list --app "$FLY_APP" --json | jq -er '.[0].id') &&
                flyctl volumes snapshots create "$volume" --app "$FLY_APP" || return 1
        fi
    fi
    # Phones get the new app from Fly.io, so what it asks must be there before.
    "$here/upload-worker.sh" "$work/release/worker.tar.gz" || return 1
    "$here/upload.sh" "$FLY_APP" "$work/release"
}

# Shows on GitHub how it went. Deploying also works without that.
report() {
    if [ "$1" = start ]; then
        deployment=$(gh api "repos/{owner}/{repo}/deployments" -f ref="$tag" -f environment=production \
            -F auto_merge=false -F 'required_contexts[]' --jq .id) || deployment=
    elif [ -n "$deployment" ]; then
        gh api "repos/{owner}/{repo}/deployments/$deployment/statuses" -f state="$1" >/dev/null || true
    fi
}

failed() {
    count=$((count + 1))
    echo "Could not $1 $tag, try $count of 5."
    case $count in
        2) tell "is not deployed yet" "It tries again by itself." ;;
        5) tell "was not deployed" "It waits for the next release now." ;;
    esac
    exit 1
}

tell() {
    notify-send --urgency=critical "Pinhole $tag $1" \
        "$2 \"journalctl --user -u pinhole-deploy\" says why." || true
}

: "${FLY_APP:?is missing}" "${FLY_API_TOKEN:?is missing}" "${GH_REPO:?is missing}" "${STATE_DIRECTORY:?is missing}"
here=$(cd "$(dirname "$0")" && pwd)
deployed=$STATE_DIRECTORY/deployed.json
# Before the login on this computer, gh has no access either.
releases=$(gh api "repos/{owner}/{repo}/releases?per_page=50") || { echo "Cannot ask GitHub."; exit 0; }
# GitHub attaches release.json last, so a draft without it is not complete yet.
newest=$(jq -r 'def number: .tag_name | ltrimstr("v") | split(".") | map(tonumber);
    map(select(.tag_name | test("^v[0-9]+[.][0-9]+[.][0-9]+$")))
    | map(select(any(.assets[]; .name == "release.json" and .state == "uploaded")))
    | max_by(number) // empty | "\(.tag_name) \(.draft)"' <<<"$releases")
[ -n "$newest" ] || exit 0
read -r tag draft <<<"$newest"
if [ -f "$deployed" ] && [ "$tag" = "v$(jq -r .version "$deployed")" ]; then exit 0; fi

# Fly.io can have no room for a while, because the disk ties the service to one computer there. So this
# waits longer after each try: 5, 15, 45 and 135 minutes.
tries=$STATE_DIRECTORY/tries-$tag
count=0
if [ -f "$tries" ]; then
    count=$(wc -l <"$tries")
    waited=$(($(date +%s) - $(stat -c %Y "$tries")))
    if [ "$count" -ge 5 ] || [ "$waited" -lt $((100 * 3 ** count)) ]; then exit 0; fi
fi
date >>"$tries"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

if [ "$draft" = true ]; then
    echo "Finishing $tag"
    if ! gh release download "$tag" --dir "$work" --pattern release.json || ! finish; then
        failed finish
    fi
fi
echo "Deploying $tag"
report start
report in_progress
if ! deploy; then
    report failure
    failed deploy
fi
report success
cp "$work/release/release.json" "$deployed"
rm -f "$STATE_DIRECTORY"/tries-*
echo "Deployed $tag"

# Drafts from while this computer was off. This release contains what they have.
jq -r --arg tag "$tag" 'def number: ltrimstr("v") | split(".") | map(tonumber);
    .[] | select(.draft and .author.login == "github-actions[bot]" and (.tag_name | test("^v[0-9]+[.][0-9]+[.][0-9]+$")))
    | .tag_name | select(number < ($tag | number))' <<<"$releases" |
    while read -r old; do gh release delete "$old" --yes && echo "Deleted the draft $old"; done || true
