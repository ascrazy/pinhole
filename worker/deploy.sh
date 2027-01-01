#!/usr/bin/env bash
# Puts the Worker on Cloudflare, at the domain in cloudflare.config.ts. See worker/README.md.
set -euo pipefail
cd "$(dirname "$0")"
settings=${PINHOLE_WORKER_SETTINGS:-$HOME/.config/pinhole/worker.env}
[ -f "$settings" ] || { echo "$settings is missing: see worker/README.md" >&2; exit 1; }
# The CLI would take a token from the environment instead of its login.
unset CLOUDFLARE_API_TOKEN PINHOLE_WORLD
set -a
# shellcheck disable=SC1090 # It is not in the repository.
. "$settings"
set +a

PINHOLE_VERSION=$(git rev-parse --short HEAD)
export PINHOLE_VERSION

npm ci --no-audit --no-fund --silent
# An answer that is on its way is paid for, so its object may finish first.
npx cf deploy --profile "${PINHOLE_WORKER_PROFILE:-pinhole-workers}" --secrets-file "$settings" \
    --durable-objects-code-update-mode deferred --message "$PINHOLE_VERSION" "$@"
