#!/usr/bin/env bash
# Creates an empty migration, named after the current time in UTC. So branches can add migrations
# without agreeing on numbers.
set -euo pipefail
cd "$(dirname "$0")/.."
if ! [[ ${1:-} =~ ^[a-z0-9_]+$ ]]; then
    echo "usage: scripts/new-migration.sh <what_it_does>" >&2
    exit 1
fi
file=server/migrations/$(date -u +%Y%m%d%H%M%S)_$1.sql
set -o noclobber
: >"$file"
echo "$file"
