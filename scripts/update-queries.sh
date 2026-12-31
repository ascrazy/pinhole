#!/usr/bin/env bash
# Checks the SQL in sqlx::query!() and its variants against the schema in server/migrations/, and stores what a
# build needs to know about it in server/.sqlx/. Building then needs no database. With --check, it changes
# nothing, and fails if that is out of date.
set -euo pipefail
cd "$(dirname "$0")/../server"
case ${1:-} in
    "" | --check) ;;
    *) echo "usage: scripts/update-queries.sh [--check]" >&2; exit 1 ;;
esac

library=$(sed -n '/^name = "sqlx"$/{n;s/^version = "\(.*\)"$/\1/p}' ../Cargo.lock)
tool=$(cargo sqlx --version | sed 's/.* //')
if [ "$tool" != "$library" ]; then
    echo "The backend uses SQLx $library, but its command line tool is $tool. Use the same in mise.toml." >&2
    exit 1
fi

folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
export DATABASE_URL=sqlite:$folder/schema.db
cargo sqlx database setup --no-dotenv >/dev/null

if [ -z "${1:-}" ]; then
    cargo sqlx prepare --no-dotenv -- --all-targets --locked
# The tool only warns about files that no query needs any more, so compare them as well.
elif ! cargo sqlx prepare --check --no-dotenv -- --all-targets --locked ||
    ! diff -rq .sqlx "${CARGO_TARGET_DIR:-../target}/sqlx-prepare-check"; then
    echo "If the queries compile, server/.sqlx/ is out of date: run scripts/update-queries.sh and commit it." >&2
    exit 1
fi
