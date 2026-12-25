#!/usr/bin/env bash
# Two branches can both add a migration with the same number, and a migration that has run somewhere
# must never change. Compares with the given commit, by default the main branch.
set -euo pipefail
cd "$(dirname "$0")/.."
base=${1:-origin/main}
status=0
twice=$(ls migrations | cut -d_ -f1 | sort | uniq -d)
if [ -n "$twice" ]; then
    echo "These migration numbers are used twice: $twice. Give the newer one the next number." >&2
    status=1
fi
changed=$(git diff --name-only --no-renames --diff-filter=MD "$base"...HEAD -- migrations)
if [ -n "$changed" ]; then
    echo "These migrations are on main already, so add a new one instead of changing them:" >&2
    echo "$changed" >&2
    status=1
fi
exit $status
