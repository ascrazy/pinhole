#!/usr/bin/env bash
# A migration that has run somewhere must never change, and two must not have the same number. One can
# also reach main after a later one, which has already run in production by then. That is fine if the
# order makes no difference. Compares with the given commit, by default the main branch.
set -euo pipefail
cd "$(dirname "$0")/.."
export LC_ALL=C
# Only needed at times, so it would be missed late.
command -v sqlite3 >/dev/null || { echo "Install sqlite3 first." >&2; exit 1; }
base=$(git merge-base "${1:-origin/main}" HEAD)
folder=server/migrations
# Until the end of 2026, they were in another folder.
before=$folder
git cat-file -e "$base:$before" 2>/dev/null || before=migrations
status=0

# problem <what is wrong> <migrations>
problem() {
    printf '%s\n%s\n' "$1" "$2" >&2
    status=1
}

# schema <migration>...: what the database looks like after running these in this order
schema() {
    local name
    {
        for name in "$@"; do
            cat "$folder/$name"
            echo ";"
        done
        echo "SELECT type, name, sql FROM sqlite_schema ORDER BY type, name;"
    } | sqlite3 -batch -bail :memory:
}

all=$(ls "$folder" | sort)
# Before there were times, migrations were counted. 0009 was the last one.
misnamed=$(grep -vE '^(000[1-9]|[0-9]{14})_[a-z0-9_]+\.sql$' <<<"$all" || true)
[ -z "$misnamed" ] || problem "Create migrations with scripts/new-migration.sh, which names them:" "$misnamed"
twice=$(cut -d_ -f1 <<<"$all" | uniq -d)
[ -z "$twice" ] || problem "These are used twice. Give the migration that is not on main the current time:" "$twice"
changed=$(git ls-tree "$base:$before" | while read -r _ _ hash name; do
    [ "$(git hash-object "$folder/$name" 2>/dev/null)" = "$hash" ] || echo "$name"
done)
[ -z "$changed" ] || problem "These are on main already, so add a new migration instead of changing them:" "$changed"
[ $status = 0 ] || exit $status

old=$(git ls-tree --name-only "$base:$before" | sort)
new=$(comm -13 <(echo "$old") <(echo "$all"))
# shellcheck disable=SC2086 # The names have no spaces.
arrival=$(printf '%s\n' "$old" $new)
if [ "$arrival" != "$all" ]; then
    # shellcheck disable=SC2086 # The names have no spaces.
    if ! fresh=$(schema $all) || ! existing=$(schema $arrival) || [ "$fresh" != "$existing" ]; then
        problem "Production has run later migrations already, and running these after them gives another \
schema. Give them the current time, in the same order:" "$new"
        diff <(echo "${fresh:-}") <(echo "${existing:-}") >&2 || true
    fi
fi
exit $status
