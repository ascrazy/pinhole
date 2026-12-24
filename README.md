# OSM Companion

Take photos of business signs, then review proposed OpenStreetMap edits beside the evidence. See the [product brief](docs/product.md), [backend plan](docs/backend-plan.md) and current work in [milestone 0](docs/milestone-0.md).

## Setup

[mise](https://mise.jdx.dev) installs the tool versions pinned in `mise.toml`: Rust, Node.js and the Cloudflare CLI. Rust also needs a C compiler, such as `build-essential` on Ubuntu or the Xcode command line tools on macOS.

```sh
brew install mise                               # or see mise's docs for other ways
echo 'eval "$(mise activate bash)"' >> ~/.bashrc  # for zsh: mise activate zsh, in ~/.zshrc
mise trust && mise install
```

Open a new terminal, and `cargo`, `node` and `cf` work inside this folder. Without shell activation, prefix commands with `mise exec --`.

To change a version, edit `mise.toml`, run `mise install && mise lock`, and commit `mise.toml`, `mise.lock` and `.mise/locks/`. For the Cloudflare CLI, keep the name `npm:cf`; plain `cf` is a different tool.

## Run

```sh
cargo run -- serve                    # http://127.0.0.1:8700/healthz
cargo run -- backup ~/backups --keep 2  # safe while the service runs
cargo run -- check                    # or: check <backup file>
cargo test
```

Settings are optional; see [osm-companion.example.toml](osm-companion.example.toml). The service has no login, so keep it on this machine or a private network.

To restore a backup, stop the service, move `osm-companion.db` and its `-wal` and `-shm` files out of the data folder, copy the backup in as `osm-companion.db`, run `check`, and start again.

## Secrets

Put them in `mise.local.toml`, which git ignores. mise loads them inside this folder.

```toml
[env]
CLOUDFLARE_ACCOUNT_ID = "..."
CLOUDFLARE_GATEWAY_ID = "osm-companion"
CLOUDFLARE_AI_GATEWAY_TOKEN = { value = "...", redact = true }
```

The token needs only the *Individual AI Gateway Run* permission. Don't name it `CLOUDFLARE_API_TOKEN`: the Cloudflare CLI would use it instead of its own login.
