#!/usr/bin/env bash
set -euo pipefail

if ! command -v trufflehog >/dev/null; then
    echo "Missing trufflehog. Run mise install and activate mise." >&2
    exit 1
fi

scan() {
    # Feed only added lines. Raw TruffleHog output can contain credentials.
    git "$@" --no-ext-diff --no-textconv --unified=0 --no-color -- |
        awk '/^diff --git / { hunk=0 } /^@@ / { hunk=1 } hunk && /^\+/ { print substr($0, 2) }' |
        trufflehog stdin --config=.trufflehog.yml --no-update --no-verification \
            --fail --fail-on-scan-errors >/dev/null 2>&1 || {
        if [ "$?" = 183 ]; then
            echo "TruffleHog found a possible secret. Review the added lines locally." >&2
        else
            echo "Secret scan failed. Check Git, TruffleHog and .trufflehog.yml." >&2
        fi
        exit 1
    }
}

if [ "$1" = staged ]; then
    scan diff --cached
    exit 0
fi

# Git supplies one update per line. A zero local ID means deletion.
while read -r local_ref tip remote_ref base; do
    case "$tip" in *[!0]*) ;; *) continue ;; esac
    # Scan all ancestors for new refs or when the old tip isn't local.
    range=$tip
    if git cat-file -e "$base^{commit}" 2>/dev/null; then
        range=$base..$tip
    fi
    scan log -p -m --format= "$range" </dev/null
done
