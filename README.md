# <img src="favicon.svg" width="32" alt=""> Pinhole

Photograph shop doors on a walk, then turn the photos into checked OpenStreetMap edits. [How it works](docs/flow.md), [data model](docs/data-model.md), [product brief](docs/product.md).

Its first name was OSM Companion. A database from then is still called `osm-companion.db`, and stays in use under that name.

| Folder | Contents |
| --- | --- |
| `src/`, `migrations/`, `tests/` | Backend: Rust, Axum and SQLite |
| `api/` | JSON types shared by the backend and the app |
| `ai/` | What the AI is asked, and what its answers mean, for both as well |
| `core/` | Finding a photo's place and comparing it with the map, for both as well |
| `phone/` | Android app: Rust and [Rune](https://github.com/anomalyco/rune) |
| `phone/design/` | How the app looks: colours, text styles, icons and components |
| `phone/gallery/` | Web page that shows all of `phone/design/` |
| `site/` | Landing page, which the backend serves at `/` |
| `deploy/` | Scripts that install the backend, publish the app and deploy releases |
| `experiments/` | Throwaway tests, with their results |

Add the photos from a walk, and the app reads them with an AI model, finds each place in OpenStreetMap and suggests changes. You check them, and each place that is done goes to OpenStreetMap right away. [All of that happens on the phone](docs/local-first.md), which also [publishes itself](docs/publishing.md). An account at OpenStreetMap is only needed for that. Without an AI, you say what is on each sign yourself.

## Setup

[mise](https://mise.jdx.dev) installs the tool versions pinned in `mise.toml`: Rust, Node.js and the Cloudflare CLI. Rust also needs a C compiler, such as `build-essential` on Ubuntu or the Xcode command line tools on macOS.

```sh
brew install mise                               # or see mise's docs for other ways
echo 'eval "$(mise activate bash)"' >> ~/.bashrc  # for zsh: mise activate zsh, in ~/.zshrc
mise trust && mise install
```

Open a new terminal, and `cargo`, `node` and `cf` work inside this folder. Without shell activation, prefix commands with `mise exec --`, also `mise install` if Rust is there already: it compiles the SQLx CLI, which takes about a minute.

To change a version, edit `mise.toml` (for the SQLx CLI, together with `sqlx` in `Cargo.lock`), run `mise install && mise lock`, and commit `mise.toml`, `mise.lock` and `.mise/locks/`. For the Cloudflare CLI, keep the name `npm:cf`; plain `cf` is a different tool.

## Develop

```sh
cargo run -- serve                      # http://127.0.0.1:8700/healthz
cargo test --workspace
cd phone && cargo run                   # the app in a desktop window; it cannot pick photos there
cd phone && cargo test                  # includes the app against a real backend
cd phone && mise exec -- ../scripts/check-android.sh   # Clippy for Android; needs the tools of the phone app
scripts/update-queries.sh               # after changing SQL or a migration, see below
scripts/check-scripts.sh                # shell scripts and workflows
cargo deny check                        # dependencies; for the phone app, add before "check":
                                        # --manifest-path phone/Cargo.toml --config deny.toml
```

GitHub [checks](.github/workflows/check.yml) every pull request: formatting, Clippy (also for Android), tests, the [migrations](#changing-the-database), the [SQL](#changing-sql), shell scripts, secrets, and the licences and sources of dependencies. It does not build the Android app. That happens on `main`, and if it fails, there is no release. **Every push to `main` goes to production**; see [Releases](#releases).

Every day, and when dependencies change, GitHub also looks for [advisories](.github/workflows/advisories.yml) about them. A new one does not stop a release. Update the dependency, or add the advisory to `deny.toml` with a reason. `deny.toml` also says which licences are fine.

Clippy does not accept an error that is ignored with `let _ =`. Handle it, or say why that is fine with `#[expect(clippy::let_underscore_must_use, reason = "...")]`.

### Changing the database

```sh
scripts/new-migration.sh add_opening_date   # creates migrations/<time in UTC>_add_opening_date.sql
scripts/check-migrations.sh                 # compares with origin/main; needs sqlite3
```

The service runs every migration that a database does not have yet, sorted by time, and makes a backup first. The first ones have numbers instead of times, and keep them, because production has recorded them.

Branches are merged in any order, so a migration can reach production after a later one. The check accepts that if both orders give the same schema. Otherwise, rename the new migration to the current time.

### Changing SQL

The SQL in `src/store/` is checked while compiling: `sqlx::query!`, `query_as!` and `query_scalar!` compare names, the number of values and the types of results with the schema. What they need to know about each query is in `.sqlx/`, so building needs no database. After changing a query or adding a migration, update it and commit it as well:

```sh
scripts/update-queries.sh           # makes an empty database from migrations/, and updates .sqlx/
scripts/update-queries.sh --check   # only looks whether it is up to date, as GitHub does
```

Until then, a changed query does not compile, with an error about `SQLX_OFFLINE`. The script shows what is really wrong with it, if anything. Correct it and run the script again.

**After merging `main`**, run the script again, also if nothing conflicts: a query from one branch may not fit a migration from the other, and an ordinary build does not notice. If files in `.sqlx/` conflict, don't edit them. Solve the other conflicts, run the script, which writes all of them anew, and `git add .sqlx`.

SQLite does not tell everything, so some columns need a hint in their name:

- `AS "can_send: bool"`, `AS "width: u32"` or `AS "state: Text<TicketState>"` names the Rust type. SQLite only knows numbers, text and bytes.
- `AS "user_id!"` says that it is never NULL, for example because of the `WHERE`, or with `GROUP BY`, where SQLx often cannot tell.
- `AS "bytes?"` says that it can be NULL. Use it after a `LEFT JOIN` and for `min()` and `max()`. If SQLx wrongly takes such a column for never NULL, a field with `Option` still compiles, and reading a NULL fails.

Queries that share a part are put together by a small macro, such as `tickets_from!`, because SQLx has to see the whole text.

### The design gallery

Colours, text styles, sizes, icons and shared components are in `phone/design/`, and the app and the gallery use the same code. `cd phone && cargo run -p pinhole-gallery` shows the gallery in a desktop window. It can show everything at the text sizes that Android offers. As a web page:

```sh
cd phone && mise exec -- rustup target add wasm32-unknown-unknown   # once
mise exec -- gallery/build.sh                                       # or --dev --watch while editing
python3 -m http.server 8000 -d target/gallery                       # http://localhost:8000
```

Building it needs Python 3.11 or newer.

The app follows the font size that is set in Android. So a style such as `BODY` is no font yet: `t.font(BODY)` makes it one, and Clippy refuses `TextStyle::new` elsewhere. What holds text has a least height instead of a fixed one, with `t.size.high(…)` for what grows with a line of text. See `phone/design/src/text_size.rs`.

### Trying things out

```sh
scripts/dev up                    # a backend and everything around it, from scratch
scripts/dev shot home.png         # a picture of the app, without an emulator
scripts/dev phone                 # the app on an emulator, or "phone full" with all of Android
scripts/dev down                  # stops everything and deletes the data
```

Each worktree has its own backend, data, ports and emulator, so several can do this at once. `scripts/dev` alone lists the other commands, such as tapping on the emulator. A [stand-in](examples/world/README.md) answers instead of OpenStreetMap and the AI, so nothing is published, nothing costs money, and there is no real photo in it. A new phone in `shot` has the example photos, and is signed in as the made-up mapper "Developer", whose AI has read them. `ACCOUNT=none scripts/dev shot home.png` shows the same photos to someone without an account and without an AI, and `PHOTOS=none` leaves them out. Both work for the emulator, too, which gets the photos when the app is installed, and reads them itself. A ChatGPT plan can be connected as well, which is a stand-in. For a trial with a real plan and example data, `PINHOLE_OPENAI=real` in the environment of the build makes the app ask OpenAI itself. "Publish" works as well, and `scripts/dev log` shows what would have been published. Signing in works on the emulator with `phone full`.

`shot` can also tap before it takes the picture: `scripts/dev shot photo.png taps.json 9` plays the taps, such as `[{"t": 3, "type": "tap", "x": 200, "y": 170}]`, and takes it after nine seconds. `{"t": 4, "type": "file-dialog", "paths": ["/full/path.jpg"]}` picks photos after a tap on "Add photos". `THEME=dark scripts/dev shot home.png` shows the dark theme.

`scripts/dev ai unpaid` lets the stand-in refuse as with a reached spend cap, and `slow`, `down` and `well` do what they say. So waiting and stopping in the middle can be tried.

`scripts/dev osm answer_lost` publishes the next place and then ends the connection before the answer, `upload_lost` ends it before the upload, and `well` brings it back. `blocked`, `withdrawn`, `overtaken` and `down` are about the account, other mappers and the server. Pictures can also show someone whom our server does not know (`ACCOUNT=osm`), or who has not signed in since phones publish themselves (`ACCOUNT=before`).

`scripts/dev offline` takes the connection away, also from the emulator, and `scripts/dev online` brings it back. Each picture starts with an empty phone, unless it has a name: `PHONE=anna scripts/dev shot home.png` keeps what the app saved for the next picture with that name. So to see what is left after a restart without a connection, take one picture before `offline` and one after it.

The emulator has a small Android, made for tests, which needs 3 GB of memory. It has no status bar, so everything is higher up than on a phone. Use `scripts/dev phone full` for what it lacks: notifications, signing in through the browser, and the space that the bars take. That one needs 4.5 GB. Each worktree has one emulator, and asking for the other Android replaces it, with all that was on it. Nobody has to be logged in at the desktop.

`phone` refuses to start an emulator when there is too little memory, and stops it after four hours. It needs Linux with systemd, Intel graphics, and the tools of [the phone app](#the-phone-app) with more Android packages, `emulator`, `system-images/android-36/aosp_atd/x86_64` and, for `full`, `system-images/android-36/google_apis/x86_64`, and the Rust target `x86_64-linux-android`.

### Without signing in

For development, `pinhole dev-session` prints a session of a made-up mapper. `dev-session "Some Mapper"` does it for someone who has an account in that database, such as in a copy of the real one. Start the backend once before. It refuses on a public server, and unless `osm_url` is missing or a stand-in on this computer.

```sh
PINHOLE_SESSION=$(cargo run -q -- dev-session) # for the app in a desktop window, or as the bearer token for curl
adb shell am start -a android.intent.action.VIEW -d "me.ascrazy.pinhole://openstreetmap?session=<session>" # for a phone or emulator
```

The second one only works in an app that was built for an address with `http://`, so never in the published one.

## Run it for real

The backend only accepts devices listed in `allowed_clients`, by their Tailscale addresses. Whoever uses the AI through them also has to [sign in](#accounts).

1. Copy [pinhole.example.toml](pinhole.example.toml) to `~/.config/pinhole/config.toml`. Set `data_dir` to `~/.local/share/pinhole/data` and `app_dir` to `~/.local/share/pinhole/app`, both as full paths.
2. Put `CLOUDFLARE_ACCOUNT_ID`, `CLOUDFLARE_GATEWAY_ID` and `CLOUDFLARE_AI_GATEWAY_TOKEN` in `~/.config/pinhole/secrets.env`, one `NAME=value` per line, readable only by you (`chmod 600`). Without them, only mappers with a ChatGPT plan can have their photos read.
3. Make it reachable. Create a [Tailscale service](https://tailscale.com/kb/1552/tailscale-services) named `pinhole` with the endpoint `tcp:443`, run the command below on this computer, and approve this host on the service's page. Then add the service's full name to `allowed_hosts`, and the phone's IPv4 **and** IPv6 Tailscale addresses to `allowed_clients`.
4. Run `deploy/install.sh`. It builds the backend, installs it as a systemd user service and starts it. Run it again after every update. `loginctl enable-linger` keeps it running while you are logged out.

```sh
sudo tailscale serve --service=svc:pinhole --https=443 http://127.0.0.1:8700
```

### The phone app

Install the tools, once:

```sh
cd phone && mise trust && mise install
mise exec -- bash -c '$ANDROID_HOME/cmdline-tools/*/bin/android sdk install \
  platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865 platform-tools'
mise exec -- rustup target add aarch64-linux-android
```

Installing the Android SDK means accepting Google's licence. Android only installs an update if it has the same signing key, so make one and keep a copy of it:

```sh
keytool -genkeypair -keystore ~/.config/pinhole/android.keystore -storepass android \
  -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname CN=Pinhole
```

`cd phone && PINHOLE_SERVER=https://pinhole.example.ts.net mise exec -- ../deploy/publish-app.sh` builds the app for the service at that address and offers it at `<service address>/app/`. Open that page on the phone to download it, or to add it to [Obtainium](https://obtainium.imranr.dev), which then installs new versions. The version number counts commits, so commit first. It is only for commits on `main`: an app from a branch is called something like `0.1.412-dev.1a2b3c4d`, after the version of `main` that the branch started from, and the next release with a newer app installs over it. That uses `origin/main`, so `git fetch` first. The build prints harmless warnings about Kotlin metadata.

Only this script, the one for Fly.io and [releases](#releases) build an app for a real server. Every other build uses `http://127.0.0.1:8700`, or another port of this computer in `PINHOLE_SERVER`, and does not compile with any other address. That way, nothing is published by accident while trying things out. For an emulator, `adb reverse tcp:8700 tcp:8700` leads that address to this computer.

### Accounts

People sign in with their OpenStreetMap account on the phone, which publishes in their name without this service. Only Pinhole AI needs an account here, and only those you invite get one. The service learns who they are, and [cannot do anything in their name](docs/publishing.md#pinhole-ai). Without the two settings below, nobody can use the AI.

1. On openstreetmap.org, under *My Settings → OAuth 2 applications*, there has to be an application. Redirect URI: `me.ascrazy.pinhole://openstreetmap`. Permissions: *sign in using OpenStreetMap*, *read user preferences* and *modify the map*. Leave *confidential* unticked. Its client ID is `CLIENT_ID` in [the app](phone/src/osm.rs).
2. In the settings file, set `osm_url = "https://www.openstreetmap.org"`, and `osm_client_id` to the same client ID.
3. Run `deploy/install.sh`.
4. Invite people by the name on their OpenStreetMap profile. This works while the service runs, with the same `--config` as below for backups:

```sh
pinhole invite "Some Mapper"
pinhole invites
pinhole uninvite "Some Mapper"   # signs them out; everything about their photos stays
pinhole forget "Some Mapper"     # deletes everything about them, also the invitation and the budget
```

Without an invitation, everything works except for Pinhole AI. An invitation is tied to the account at the first sign-in, so a changed name does no harm. Unless the service is public, everyone also needs a device in `allowed_clients`.

#### What the AI may cost

Reading photos and finding their places costs money. Each user can spend `ai_budget_per_user`, by default $0.0125, which is enough for about ten photos. It does not renew. Once it is used up, new photos wait, and the app says so. Give someone more while the service runs, and their app goes on with the photos: within 15 seconds if it is open, and otherwise once they open it:

```sh
pinhole give "Some Mapper" 0.50   # dollars, on top of what is left: about 400 photos
pinhole invites                   # also says about how many photos each budget is still enough for
```

Every request that costs something counts, whatever happens to the photo or the account afterwards. So after an account is deleted, its OpenStreetMap number stays, with what it spent and got. The invitation stays as well, until `pinhole uninvite`. Only `pinhole forget` deletes all of it, so whoever is invited again afterwards starts like someone new. Their phone keeps its photos, and backups keep what they have. [How it is counted](docs/data-model.md#budgets-for-the-ai).

**The service has no limit for everyone together.** Set a spend cap on the gateway in Cloudflare's dashboard. While it is reached, or while there are no credits, all photos wait without failing. Each app asks again every five minutes while it is open.

The database still has the encrypted OpenStreetMap tokens of those who signed in before phones published themselves. The service only uses them to [finish what it got before](docs/publishing.md#who-sends-it). The key is `token-key` in the data folder and not part of backups. Deleting an account in the app does not reach into backups.

Mappers can also sign in with ChatGPT in the app. [Their own plan](docs/reading.md#a-chatgpt-plan) then reads their photos, and costs you nothing.

### Whom OpenStreetMap can contact

The service and the app ask OpenStreetMap. Whoever runs that wants to know [whom to contact](https://operations.osmfoundation.org/policies/api/) before they have to block an app. Put a public web page or an email address into the environment as `PINHOLE_CONTACT`: in `secrets.env` at home, or with `flyctl secrets set --app <app> PINHOLE_CONTACT=...` on Fly.io. OpenStreetMap then gets it with every request, and nobody else does. The phones get the map and the places themselves, and say which app they are and the address of your service instead. It is not a setting in the file, so that nobody's address ends up in the repository. Without it, the log has a warning.

### On Fly.io

Instead of the computer at home. The service then has a public address, so only [signing in](#accounts) protects it, and the device list does not matter. The client ID of [the OAuth application](#accounts) is in [the settings](deploy/fly/pinhole.toml). The service stops by itself after five minutes without a request, once all places are sent, and Fly starts it again for the next request.

To move there with the data, stop the service at home first, so that no two services send places. Then copy a [backup](#backup) to `/data/pinhole` on the app's disk, as `pinhole.db`. At home, `moved = true` keeps offering the phone app.

Once per app:

```sh
flyctl auth login
flyctl apps create <app> --org personal
```

Then create a deploy token on the app's page on Fly.io, under *Tokens*, and put it in `~/.config/pinhole/deploy.env`, as described under [releases](#releases). It is only good for that app. Don't put it in `mise.local.toml`: every command in this folder would then have it, and not only releases.

With that token in the environment, `mise exec -- deploy/fly/deploy.sh <app>` builds the backend and the phone app on this computer, uploads them and starts the backend. It needs the tools and the signing key of [the phone app](#the-phone-app). Afterwards, [releases](#releases) do that by themselves. The version of the backend, such as 0.1.60, counts the commits. The script ends with an error if the new version of the app cannot be downloaded afterwards. The database is on the disk of a single machine: never start a second one. Fly copies the disk every day and keeps the copies for 14 days.

To read photos, it needs the three `CLOUDFLARE_` values below as secrets (`flyctl secrets import --app <app> --stage`). `PINHOLE_CONTACT` [belongs there](#whom-openstreetmap-can-contact) as well.

The same image has the phone app, built from the same commit. Everyone can download it at `https://<app>.fly.dev/app/`, because there is nothing secret in it, and only invited people can sign in. If only the backend changes, the phone app keeps its version. When a change of the backend needs a newer app, raise `GENERATION` in `api/src/lib.rs`, and older ones ask for the update.

Invite people while the service is awake, for example right after opening the app: `flyctl ssh console --app <app> -C "/pinhole --config /pinhole.toml invite SomeMapper"`.

Photos stay on the phones. Pictures that older versions of the app uploaded are deleted when the service starts ([forget.rs](src/forget.rs)), and so are copies of the database from before an update of its schema once they are 14 days old. This counts what is left:

```sh
flyctl ssh console --app <app> -C "/pinhole --config /pinhole.toml pictures"
```

#### An address of your own

1. `flyctl certs add pinhole.example.org --app <app>` shows which DNS records it needs. Add them, also `_acme-challenge` and `_fly-ownership`, with which the certificate can be renewed behind a proxy. `flyctl certs check` says when it is ready.
2. Set `PINHOLE_URL` in `deploy.env` and the variable `PINHOLE_SERVER` on GitHub to the address, without a slash at the end. Only then merge a change to `deploy/build-app.sh`, which says why.

The address from Fly.io keeps working, also for older versions of the app.

If Cloudflare proxies the address, its encryption mode has to be *Full (strict)*. With *Flexible*, every request is redirected to itself forever. A configuration rule sets it for one address only. The same rule should turn off the *Browser Integrity Check*, because the phone app is no browser.

### Releases

1. A push to `main` starts the checks. Next to them, GitHub builds the backend and the phone app. If all of that works, it makes a release such as `v0.2.150`, as a draft, and its tag.
2. A computer that has the keys looks for a new draft every minute. It signs the app, publishes the release and deploys it to Fly.io.

The tag leads to a commit of its own, which `deploy/release-commit.sh` makes. It comes right after the commit on `main` and only writes the app's version into `phone/AndroidManifest.xml`. On `main`, that file always has a placeholder, so **a pull request never changes the version**. The release's number counts all commits on `main`. The app has the number of the last change to the app, so an app that did not change keeps its version. A release that was skipped can leave a tag behind.

So a release holds exactly the programs that were deployed. The settings in `deploy/fly` are not attached: the computer gets them from the repository, at the commit of the release. GitHub has neither the signing key nor a token for Fly.io, and cannot start anything on that computer. The computer needs no copy of this repository. It only handles files, and runs nothing from a release.

If there are several drafts, for example because the computer was off, it takes the newest and deletes the others. If the schema of the database changed, it copies the disk on Fly.io first. If something fails, for example because Fly.io has no room at the moment, it tries again after 5, 15, 45 and 135 minutes, and then waits for the next release. It shows a notification after the second and after the last try. The repository's page on GitHub lists each try under *Deployments*.

On GitHub, set the variable `PINHOLE_SERVER` to the address that the app talks to, such as `https://<app>.fly.dev` or [an address of your own](#an-address-of-your-own). The computer needs:

- [mise](https://mise.jdx.dev), `jq`, and `gh`, logged in with write access. After a restart, nothing happens before you log in, because `gh` cannot read its login earlier.
- The Android SDK's build tools and `android.keystore`, both from [the phone app](#the-phone-app).
- `~/.config/pinhole/deploy.env`, readable only by you (`chmod 600`). Create a deploy token on the app's page on Fly.io, under *Tokens*:

```sh
FLY_APP=<app>
FLY_API_TOKEN="FlyV1 ..."
PINHOLE_URL=https://pinhole.example.org   # only with an address of your own
```

Then run `deploy/auto/install.sh`. **Run it again after changing `deploy/auto`, `deploy/sign-app.sh` or `deploy/fly/upload.sh`**, because a release cannot change what runs on that computer.

```sh
journalctl --user -u pinhole-deploy -f                     # what it does
rm ~/.local/state/pinhole-deploy/tries-*                   # try the same release again
systemctl --user disable --now pinhole-deploy.timer        # stop deploying
```

To take a change back, revert it with a pull request. An older release is never deployed again, because the database only moves forward. A migration that ran cannot be reverted, only followed by another one.

### Backup

```sh
backend=~/.local/share/pinhole/pinhole
$backend --config ~/.config/pinhole/config.toml backup ~/backups --keep 2   # safe while it runs
$backend --config ~/.config/pinhole/config.toml check                       # or: check <backup file>
```

To restore, stop the service, move `pinhole.db` (or `osm-companion.db`, if it is from before the app was renamed) and its `-wal` and `-shm` files out of the data folder, copy the backup in as `pinhole.db`, run `check`, and start again.

## Secrets

Put them in `mise.local.toml`, which git ignores. mise loads them inside this folder.

```toml
[env]
CLOUDFLARE_ACCOUNT_ID = "..."
CLOUDFLARE_GATEWAY_ID = "pinhole"
CLOUDFLARE_AI_GATEWAY_TOKEN = { value = "...", redact = true }
```

The token needs only the *Individual AI Gateway Run* permission. Don't name it `CLOUDFLARE_API_TOKEN`: the Cloudflare CLI would use it instead of its own login.

## Secret scanning

After `mise install`, run `mise exec -- lefthook install` once per clone. Lefthook then runs TruffleHog offline on staged changes before committing and on outgoing commits before pushing. New branches scan their full history.

If blocked, review the added lines locally with `git diff --cached` or `git log -p` for outgoing commits. The hook hides scanner output because it may contain secrets. Move secrets to the ignored local file, then restage or rewrite the affected commits. Revoke and replace any leaked token immediately. Removing it from Git alone is insufficient.

## OpenStreetMap

Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright), available under the Open Database License. OpenStreetMap is a trademark of the OpenStreetMap Foundation, and is used with their permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation. [How Pinhole follows OpenStreetMap's rules](docs/openstreetmap.md).

## License

The code is under the [MIT license](LICENSE). Data from OpenStreetMap, such as the opening hours in `core/tests` and `experiments/m0/fixtures`, stays under the Open Database License. The types of places in `phone/src/presets.tsv` come from the [iD editor's presets](https://github.com/openstreetmap/id-tagging-schema), under the ISC license in that file. `scripts/update-presets.py` fetches newer ones.
