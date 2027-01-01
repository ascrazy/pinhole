#!/usr/bin/env bash
# Makes this computer sign and deploy every release by itself. Run it again after changing one of the
# files below: a release cannot change what runs here.
set -euo pipefail
cd "$(dirname "$0")"
settings=~/.config/pinhole
for file in deploy.env android.keystore; do
    if [ ! -f "$settings/$file" ]; then
        echo "Missing $settings/$file. See \"Releases\" in README.md." >&2
        exit 1
    fi
done
for name in PINHOLE_URL CLOUDFLARE_API_TOKEN CLOUDFLARE_ACCOUNT_ID; do
    if ! grep -q "^$name=." "$settings/deploy.env"; then
        echo "Missing $name in $settings/deploy.env. See \"Releases\" in README.md." >&2
        exit 1
    fi
done
to=~/.local/share/pinhole-deploy
install -D -m 755 -t "$to" deploy-release.sh ../sign-app.sh ../upload-worker.sh
# Releases went to Fly.io as well until 2027.
rm -f "$to/upload.sh"
install -m 644 mise.toml "$to/"
(cd "$to" && mise trust --quiet && mise install --quiet)
install -D -m 644 -t ~/.config/systemd/user pinhole-deploy.service pinhole-deploy.timer
systemctl --user daemon-reload
systemctl --user enable --now pinhole-deploy.timer
systemctl --user --no-pager list-timers pinhole-deploy.timer
