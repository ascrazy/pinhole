#!/bin/sh
set -eu

if ! command -v gitleaks >/dev/null; then
    echo "Missing gitleaks. Run mise install and activate mise." >&2
    exit 1
fi

if [ "$1" = staged ]; then
    exec gitleaks git --redact --staged
fi

# Git supplies one update per line. A zero local ID means deletion.
while read -r local_ref tip remote_ref base; do
    case "$tip" in *[!0]*) ;; *) continue ;; esac
    # Scan all ancestors for new refs or when the old tip isn't local.
    range=$tip
    if git cat-file -e "$base^{commit}" 2>/dev/null; then
        range=$base..$tip
    fi
    gitleaks git --redact --log-opts="-m $range" </dev/null
done
