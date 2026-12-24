#!/usr/bin/env bash
# Builds the backend, installs it as a systemd user service and restarts it.
set -euo pipefail
cd "$(dirname "$0")/.."
config=~/.config/osm-companion/config.toml
if [ ! -f "$config" ]; then
    echo "Create $config first, for example from osm-companion.example.toml." >&2
    exit 1
fi
cargo build --release
install -d -m 700 ~/.local/share/osm-companion ~/.config/systemd/user
install -m 755 target/release/osm-companion ~/.local/share/osm-companion/osm-companion.new
mv ~/.local/share/osm-companion/osm-companion{.new,}
install -m 644 deploy/osm-companion.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable osm-companion
systemctl --user restart osm-companion
sleep 1
systemctl --user --no-pager --lines 5 status osm-companion
