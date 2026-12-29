#!/usr/bin/env bash
# Makes the commit that a release is built from, and prints its hash. It is the commit that is checked
# out, with the app's version written into phone/AndroidManifest.xml. Only the tag of the release leads
# to it: main keeps a placeholder, so pull requests never touch the version, and nothing is pushed to
# main. This changes no branch and no file here.
#
# The result is always the same for the same commit, so every job on GitHub can make it by itself.
set -euo pipefail
cd "$(dirname "$0")/.."
file=phone/AndroidManifest.xml
app=$(deploy/app-version.sh)
if [[ $app == *-* ]]; then
    echo "Releases are only made from main." >&2
    exit 1
fi
manifest=$(git show "HEAD:$file" |
    sed -e "s/android:versionCode=\"[0-9]*\"/android:versionCode=\"$app\"/" \
        -e "s/android:versionName=\"[^\"]*\"/android:versionName=\"0.1.$app\"/")
if [[ $manifest != *"android:versionCode=\"$app\""*"android:versionName=\"0.1.$app\""* ]]; then
    echo "Cannot find the version in $file." >&2
    exit 1
fi

# A list of files of its own, so that the one of this checkout stays as it is.
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export GIT_INDEX_FILE=$work/index
git read-tree HEAD
git update-index --cacheinfo "100644,$(git hash-object -w --stdin <<<"$manifest"),$file"

date=$(git log -1 --format=%cI)
export GIT_AUTHOR_NAME="github-actions[bot]" GIT_COMMITTER_NAME="github-actions[bot]"
export GIT_AUTHOR_EMAIL="41898282+github-actions[bot]@users.noreply.github.com"
export GIT_COMMITTER_EMAIL=$GIT_AUTHOR_EMAIL GIT_AUTHOR_DATE=$date GIT_COMMITTER_DATE=$date
git commit-tree --no-gpg-sign -p HEAD -m "Release 0.1.$(git rev-list --count HEAD)" \
    -m "With version 0.1.$app of the app." "$(git write-tree)"
