#!/usr/bin/env bash
# Makes this computer deploy every release by itself. Run it again after changing the service or the
# timer. The script that they start updates itself.
set -euo pipefail
cd "$(dirname "$0")"
settings=~/.config/osm-companion/deploy.env
clone=~/.local/share/osm-companion/releases
if [ ! -f "$settings" ]; then
    echo "Create $settings first. See \"Releases\" in README.md." >&2
    exit 1
fi
if [ ! -d "$clone" ]; then git clone --quiet "$(git remote get-url origin)" "$clone"; fi
install -D -m 644 -t ~/.config/systemd/user pinhole-deploy.service pinhole-deploy.timer
systemctl --user daemon-reload
systemctl --user enable --now pinhole-deploy.timer
systemctl --user --no-pager list-timers pinhole-deploy.timer
