#!/usr/bin/env bash
# Finishes the newest release on GitHub and puts it on Cloudflare. A timer starts this every minute.
#
# GitHub builds a release as a draft, with an app that is not signed. This signs it, deploys the Workers, and
# then publishes the release. It only handles files: nothing in a release runs on this computer. Needs GH_REPO,
# PINHOLE_URL and what upload-worker.sh needs, and keeps notes in STATE_DIRECTORY.
# See "Releases" in README.md.
set -euo pipefail

# Whether one commit comes after another, or is the same: identical, ahead, behind or diverged.
compare() { gh api "repos/{owner}/{repo}/compare/$1...$2" --jq .status; }

sign() {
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
}

deploy() {
    local commit app
    gh release download "$tag" --dir "$work/release" || return 1
    commit=$(jq -er .commit "$work/release/release.json") &&
        app=$(jq -er .app "$work/release/release.json") || return 1
    # What a Worker has stored only moves forward, so older code must not come back.
    if [ -f "$deployed" ] && [ "$(compare "$(jq -r .commit "$deployed")" "$commit")" != ahead ]; then
        echo "$tag does not contain $(jq -r .version "$deployed"), which is running."
        return 1
    fi
    if [ ! -f "$work/release/pinhole-$app.apk" ]; then
        echo "$tag has no signed app $app."
        return 1
    fi
    "$here/upload-worker.sh" "$work/release/worker.tar.gz" || return 1
    # The download page offers the newest release that is published. So what the new app asks must be there before.
    if [ "$draft" = true ]; then
        gh release edit "$tag" --draft=false >/dev/null || return 1
        draft=false
        echo "Published $tag"
    fi
    # The pages find new releases by themselves. This is only for changes to the pages, and comes along with releases
    # because these are how anything gets here.
    "$here/upload-worker.sh" "$work/release/site.tar.gz" "$PINHOLE_URL" || return 1
    offers "$app"
}

# Waits until the download page has found the app by itself, and the app can be downloaded there.
offers() {
    local page
    for _ in {1..30}; do
        page=$(curl -fsS --max-time 10 "$PINHOLE_URL/app/") || page=
        if [[ $page == *"/pinhole-$1.apk\""* ]] &&
            curl -fsSL --max-time 30 --range 0-99 --output /dev/null "$PINHOLE_URL/app/files/pinhole-$1.apk"; then
            echo "$PINHOLE_URL/app/ offers $1"
            return
        fi
        sleep 10
    done
    echo "$PINHOLE_URL/app/ does not offer $1."
    return 1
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

: "${PINHOLE_URL:?is missing}" "${GH_REPO:?is missing}" "${STATE_DIRECTORY:?is missing}"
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

# Waits longer after each try: 5, 15, 45 and 135 minutes.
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
    if ! gh release download "$tag" --dir "$work" --pattern release.json || ! sign; then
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
