#!/usr/bin/env bash
# Builds the backend, installs it as a systemd user service and restarts it.
set -euo pipefail
cd "$(dirname "$0")/.."
config=~/.config/pinhole/config.toml
if [ ! -f "$config" ]; then
    echo "Create $config first, for example from server/pinhole.example.toml." >&2
    exit 1
fi
cargo build --release
install -d -m 700 ~/.local/share/pinhole ~/.config/systemd/user
install -m 755 target/release/pinhole ~/.local/share/pinhole/pinhole.new
mv ~/.local/share/pinhole/pinhole{.new,}
install -m 644 deploy/pinhole.service ~/.config/systemd/user/
systemctl --user daemon-reload
systemctl --user enable pinhole
systemctl --user restart pinhole
sleep 1
systemctl --user --no-pager --lines 5 status pinhole
