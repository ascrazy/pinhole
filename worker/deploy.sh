#!/usr/bin/env bash
# Puts the Worker on Cloudflare, under the name in cloudflare.config.ts. That is not the real service, which runs on
# Fly.io. See worker/README.md.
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

# The newest app that was released.
release=$(gh release view --repo ascrazy/pinhole --json assets \
    --jq '.assets[] | select(.name | test("^pinhole-[0-9.]+[.]apk$")) | .url')
app=${release##*/pinhole-}
export PINHOLE_APP_URL=$release PINHOLE_APP_VERSION=${app%.apk}
PINHOLE_VERSION=$(git rev-parse --short HEAD)
export PINHOLE_VERSION

npm ci --no-audit --no-fund --silent
# An answer that is on its way is paid for, so its object may finish first.
npx cf deploy --profile "${PINHOLE_WORKER_PROFILE:-pinhole-workers}" --secrets-file "$settings" \
    --durable-objects-code-update-mode deferred --message "$PINHOLE_VERSION" "$@"
