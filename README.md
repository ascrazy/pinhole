# OSM Companion

Photograph shop doors on a walk, then turn the photos into checked OpenStreetMap edits. [How it works](docs/flow.md), [data model](docs/data-model.md), [product brief](docs/product.md).

| Folder | Contents |
| --- | --- |
| `src/`, `migrations/`, `tests/` | Backend: Rust, Axum and SQLite |
| `api/` | JSON types shared by the backend and the app |
| `phone/` | Android app: Rust and [Rune](https://github.com/anomalyco/rune) |
| `deploy/` | systemd service for the backend |
| `experiments/` | Throwaway tests, with their results |

So far, the app collects photos into walks, and the backend reads them with an AI model. Finding the places in OpenStreetMap comes next.

## Setup

[mise](https://mise.jdx.dev) installs the tool versions pinned in `mise.toml`: Rust, Node.js and the Cloudflare CLI. Rust also needs a C compiler, such as `build-essential` on Ubuntu or the Xcode command line tools on macOS.

```sh
brew install mise                               # or see mise's docs for other ways
echo 'eval "$(mise activate bash)"' >> ~/.bashrc  # for zsh: mise activate zsh, in ~/.zshrc
mise trust && mise install
```

Open a new terminal, and `cargo`, `node` and `cf` work inside this folder. Without shell activation, prefix commands with `mise exec --`.

To change a version, edit `mise.toml`, run `mise install && mise lock`, and commit `mise.toml`, `mise.lock` and `.mise/locks/`. For the Cloudflare CLI, keep the name `npm:cf`; plain `cf` is a different tool.

## Develop

```sh
cargo run -- serve                      # http://127.0.0.1:8700/healthz
cargo test --workspace
cd phone && cargo run                   # the app in a desktop window; it cannot pick photos there
cd phone && cargo test                  # includes the app against a real backend
```

## Run it for real

The backend has no login. Instead it only accepts devices listed in `allowed_clients`, by their Tailscale address.

1. Copy [osm-companion.example.toml](osm-companion.example.toml) to `~/.config/osm-companion/config.toml`. Set `data_dir` to `~/.local/share/osm-companion/data` as a full path, `bind` and `allowed_hosts` to this computer's Tailscale address, and `allowed_clients` to the phone's.
2. Put `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_GATEWAY_ID` and `CLOUDFLARE_AI_GATEWAY_TOKEN` in `~/.config/osm-companion/secrets.env`, one `NAME=value` per line, readable only by you (`chmod 600`). Without them, photos are stored but not read.
3. Run `deploy/install.sh`. It builds the backend, installs it as a systemd user service and starts it. Run it again after every update. `loginctl enable-linger` keeps it running while you are logged out.
4. Put the backend's address in `mise.local.toml`, under `[env]`: `OSM_COMPANION_SERVER = "http://100.64.0.1:8700"`.
5. Build the app and copy the APK to the phone:

```sh
cd phone && mise trust && mise install
mise exec -- bash -c '$ANDROID_HOME/cmdline-tools/*/bin/android sdk install \
  platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865 platform-tools'
mise exec -- rustup target add aarch64-linux-android
mise exec -- bash -c 'ANDROID_NDK_LATEST_HOME=$ANDROID_HOME/ndk/29.0.14206865 \
  rune android build --abi arm64-v8a --release'
```

Installing the Android SDK means accepting Google's licence. The build prints harmless warnings about Kotlin metadata.

### Backup

```sh
backend=~/.local/share/osm-companion/osm-companion
$backend --config ~/.config/osm-companion/config.toml backup ~/backups --keep 2   # safe while it runs
$backend --config ~/.config/osm-companion/config.toml check                       # or: check <backup file>
```

To restore, stop the service, move `osm-companion.db` and its `-wal` and `-shm` files out of the data folder, copy the backup in as `osm-companion.db`, run `check`, and start again.

## Secrets

Put them in `mise.local.toml`, which git ignores. mise loads them inside this folder.

```toml
[env]
CLOUDFLARE_ACCOUNT_ID = "..."
CLOUDFLARE_GATEWAY_ID = "osm-companion"
CLOUDFLARE_AI_GATEWAY_TOKEN = { value = "...", redact = true }
```

The token needs only the *Individual AI Gateway Run* permission. Don't name it `CLOUDFLARE_API_TOKEN`: the Cloudflare CLI would use it instead of its own login.

## Secret scanning

After `mise install`, run `mise exec -- lefthook install` once per clone. With mise active, Lefthook runs TruffleHog offline on staged changes before committing and on outgoing commits before pushing. New branches scan their full history.

If blocked, review the added lines locally with `git diff --cached` or `git log -p` for outgoing commits. The hook hides scanner output because it may contain secrets. Move secrets to the ignored local file, then restage or rewrite the affected commits. Revoke and replace any leaked token immediately. Removing it from Git alone is insufficient.
