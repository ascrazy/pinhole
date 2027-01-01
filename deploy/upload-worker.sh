#!/usr/bin/env bash
# Puts a file that build-worker.sh made on Cloudflare. Needs CLOUDFLARE_API_TOKEN, CLOUDFLARE_ACCOUNT_ID and cf. What
# the Worker keeps secret is at Cloudflare since worker/deploy.sh, and stays as it is. So do routes that lead to it. If
# it has no domain in its settings, the address has to be given.
set -euo pipefail
file=$(realpath "${1:?"usage: upload-worker.sh <worker.tar.gz> [address]"}")
: "${CLOUDFLARE_API_TOKEN:?is missing}" "${CLOUDFLARE_ACCOUNT_ID:?is missing}"
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# Only the code for Cloudflare and its settings. The tool would run other files, such as cloudflare.config.ts.
tar -xzf "$file" -C "$work" .cloudflare/output
cd "$work"
settings=.cloudflare/output/v1/workers/default/worker.config.json
version=$(jq -er .env.VERSION.value "$settings")
address=${2:-https://$(jq -er '.domains[0]' "$settings")}
# An answer that is on its way is paid for, so its object may finish first.
cf deploy --prebuilt --durable-objects-code-update-mode deferred --message "$version"
# It takes a moment until the new one answers everywhere.
for _ in {1..20}; do
    running=$(curl -fsS --max-time 10 "$address/healthz" | jq -r .version) || running=
    if [ "$running" = "$version" ]; then
        echo "Running $version at $address"
        exit 0
    fi
    sleep 3
done
echo "$address does not run $version, but ${running:-nothing}." >&2
exit 1
