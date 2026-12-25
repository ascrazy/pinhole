# <img src="favicon.svg" width="32" alt=""> Pinhole

Photograph shop doors on a walk, then turn the photos into checked OpenStreetMap edits. [How it works](docs/flow.md), [data model](docs/data-model.md), [product brief](docs/product.md).

Its first name was OSM Companion. The code, the folders, the service and the app's Android ID are still called `osm-companion`, because renaming them would break updates and links.

| Folder | Contents |
| --- | --- |
| `src/`, `migrations/`, `tests/` | Backend: Rust, Axum and SQLite |
| `api/` | JSON types shared by the backend and the app |
| `phone/` | Android app: Rust and [Rune](https://github.com/anomalyco/rune) |
| `deploy/` | Scripts that install the backend and publish the app |
| `experiments/` | Throwaway tests, with their results |

Add the photos from a walk, and the backend reads them with an AI model, finds each place in OpenStreetMap and suggests changes. You check them on the phone, and each place that is done goes to OpenStreetMap right away.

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

The backend has no login. Instead it only accepts devices listed in `allowed_clients`, by their Tailscale addresses.

1. Copy [osm-companion.example.toml](osm-companion.example.toml) to `~/.config/osm-companion/config.toml`. Set `data_dir` to `~/.local/share/osm-companion/data` and `app_dir` to `~/.local/share/osm-companion/app`, both as full paths.
2. Put `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_GATEWAY_ID` and `CLOUDFLARE_AI_GATEWAY_TOKEN` in `~/.config/osm-companion/secrets.env`, one `NAME=value` per line, readable only by you (`chmod 600`). Without them, photos are stored but not read.
3. Make it reachable. Create a [Tailscale service](https://tailscale.com/kb/1552/tailscale-services) named `osm-companion` with the endpoint `tcp:443`, run the command below on this computer, and approve this host on the service's page. Then add the service's full name to `allowed_hosts`, and the phone's IPv4 **and** IPv6 Tailscale addresses to `allowed_clients`.
4. Run `deploy/install.sh`. It builds the backend, installs it as a systemd user service and starts it. Run it again after every update. `loginctl enable-linger` keeps it running while you are logged out.

```sh
sudo tailscale serve --service=svc:osm-companion --https=443 http://127.0.0.1:8700
```

### The phone app

Put the service's address in `mise.local.toml`, under `[env]`: `OSM_COMPANION_SERVER = "https://osm-companion.example.ts.net"`. Then install the tools, once:

```sh
cd phone && mise trust && mise install
mise exec -- bash -c '$ANDROID_HOME/cmdline-tools/*/bin/android sdk install \
  platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865 platform-tools'
mise exec -- rustup target add aarch64-linux-android
```

Installing the Android SDK means accepting Google's licence. Android only installs an update if it has the same signing key, so make one and keep a copy of it:

```sh
keytool -genkeypair -keystore ~/.config/osm-companion/android.keystore -storepass android \
  -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname CN=OSM-Companion
```

`cd phone && mise exec -- ../deploy/publish-app.sh` builds the app and offers it at `<service address>/app/`. Open that page on the phone to download it, or to add it to [Obtainium](https://obtainium.imranr.dev), which then installs new versions. The version number counts commits, so commit first. The build prints harmless warnings about Kotlin metadata.

### Sending to OpenStreetMap

Off until you connect an account. Until then, places that are done wait. **Once it is connected, all of them are sent**, and after that each one five seconds after you tap "Done". What is done cannot be changed in the app any more.

1. On openstreetmap.org, under *My Settings → OAuth 2 applications*, register an application. Redirect URI: `urn:ietf:wg:oauth:2.0:oob`. Permissions: *read user preferences* and *modify the map*. Leave *confidential* unticked.
2. Set `osm_url = "https://www.openstreetmap.org"` in the settings file, and run `deploy/install.sh`.
3. Run `osm-companion login <client ID>` with the same `--config`, as below for backups. The token is stored in the data folder as `osm-token`, and not in backups. Delete that file to turn sending off.

To try it on `https://master.apis.dev.openstreetmap.org`, use another data folder. That site has its own accounts, and its map does not know your places: new ones would count as sent, and all others would come back to be checked again.

### On Fly.io

Instead of the computer at home. The service then has a public address, so [its settings](deploy/fly/pinhole.toml) make every request need a token: `Authorization: Bearer <token>`. It does not start without one. It stops by itself after five minutes without a request, once all photos are read and all places are sent, and Fly starts it again for the next request.

To move there with the data, stop the service at home first, so that no two services send places. Then copy a [backup](#backup) and `osm-token` to `/data/pinhole` on the app's disk, as `osm-companion.db` and `osm-token`. At home, `moved = true` keeps offering the phone app.

Put an organization token as `FLY_API_TOKEN` in `mise.local.toml`. Then, once per app:

```sh
flyctl apps create <app> --org personal
(umask 077 && echo "OSM_COMPANION_TOKEN=$(openssl rand -hex 32)" > ~/.config/osm-companion/fly.env)
flyctl secrets import --app <app> --stage < ~/.config/osm-companion/fly.env
```

`mise exec -- deploy/fly/deploy.sh <app>` builds the backend and the phone app, uploads them and starts the backend. It needs the tools and the signing key of [the phone app](#the-phone-app). Run it again for every update. The database is on the disk of a single machine: never start a second one. Fly copies the disk every day and keeps the copies for 14 days.

To read photos, it needs the three `CLOUDFLARE_` values below as secrets as well.

The same image has the phone app, built from the same commit. Everyone can download it at `https://<app>.fly.dev/app/`, because there is nothing secret in it: it asks for the token when it starts for the first time, and keeps it in Android's safe place for secrets. If only the backend changes, the phone app keeps its version. When a change of the backend needs a newer app, raise `OLDEST_APP` in `src/api/mod.rs`, and older ones ask for the update.

Once a place is on the map, the original of its photo is replaced by a copy of at most 2000 pixels, because the free disk is small. The original stays on the phone.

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
