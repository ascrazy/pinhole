# <img src="favicon.svg" width="32" alt=""> Pinhole

Photograph shop doors on a walk, then turn the photos into checked OpenStreetMap edits. [How it works](docs/flow.md), [data model](docs/data-model.md), [product brief](docs/product.md), [local diagnostics](docs/diagnostics.md).

Its first name was OSM Companion. A database from then is still called `osm-companion.db`, and stays in use under that name.

| Folder | Contents |
| --- | --- |
| `app/` | Android app: Rust and [Rune](https://github.com/anomalyco/rune) |
| `app/core/` | What the app knows, finding a photo's place, comparing it with the map, and publishing, without knowing where anything is stored |
| `app/ai/` | What the AI is asked, and what its answers mean |
| `app/design/` | How the app looks: colours, text styles, icons and components |
| `app/gallery/` | Web page that shows all of `app/design/` |
| `protocol/` | Rust types and limits for the API that the app uses |
| `dev/world/` | [Stands in](dev/world/README.md) for everything around them, for trying things out and for tests |
| `worker/` | [Pinhole AI for Cloudflare Workers](worker/README.md), which the published app asks: TypeScript |
| `site/` | [Landing page and download page](site/README.md), with their own Worker in `site/worker/` |
| `deploy/` | Scripts that build the app and deploy releases |
| `experiments/` | Throwaway tests, with their results |

The app has its own Cargo workspace and lockfile. The root workspace builds the protocol and the local stand-ins. Phone integration tests run the [AI Worker](worker/README.md) locally in Miniflare.

Add the photos from a walk, and the app reads them with an AI model, finds each place in OpenStreetMap and suggests changes. You check them, and each place that is done goes to OpenStreetMap right away. [All of that happens on the phone](docs/local-first.md), which also [publishes itself](docs/publishing.md). An account at OpenStreetMap is only needed for that. Without an AI, you say what is on each sign yourself.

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
npm ci --prefix worker                  # needed by the phone integration tests
cargo test --workspace
cd app && cargo run                   # the app in a desktop window; it cannot pick photos there
cd app && cargo test                  # includes the app against a real backend
cd app && mise exec -- ../scripts/check-android.sh   # Clippy for Android; needs the tools of the phone app
scripts/check-scripts.sh                # shell scripts and workflows
cargo deny check                        # dependencies; for the phone app, add before "check":
                                        # --manifest-path app/Cargo.toml --config deny.toml
```

GitHub [checks](.github/workflows/check.yml) every pull request: formatting, Clippy (also for Android), tests, shell scripts, secrets, and the licences and sources of dependencies. It does not build the Android app. That happens on `main`, and if it fails, there is no release. **Every push to `main` goes to production**; see [Releases](#releases).

Every day, and when dependencies change, GitHub also looks for [advisories](.github/workflows/advisories.yml) about them. A new one does not stop a release. Update the dependency, or add the advisory to `deny.toml` with a reason. `deny.toml` also says which licences are fine.

Clippy does not accept an error that is ignored with `let _ =`. Handle it, or say why that is fine with `#[expect(clippy::let_underscore_must_use, reason = "...")]`.

### The design gallery

Colours, text styles, sizes, icons and shared components are in `app/design/`, and the app and the gallery use the same code. `cd app && cargo run -p pinhole-gallery` shows the gallery in a desktop window. It can show everything at the text sizes that Android offers. As a web page:

```sh
cd app && mise exec -- rustup target add wasm32-unknown-unknown   # once
mise exec -- gallery/build.sh                                       # or --dev --watch while editing
python3 -m http.server 8000 -d target/gallery                       # http://localhost:8000
```

Building it needs Python 3.11 or newer.

The app follows the font size that is set in Android. So a style such as `BODY` is no font yet: `t.font(BODY)` makes it one, and Clippy refuses `TextStyle::new` elsewhere. What holds text has a least height instead of a fixed one, with `t.size.high(…)` for what grows with a line of text. See `app/design/src/text_size.rs`.

### Trying things out

```sh
scripts/dev up                    # a backend and everything around it, from scratch
scripts/dev shot home.png         # a picture of the app, without an emulator
scripts/dev phone                 # the app on an emulator, or "phone full" with all of Android
scripts/dev down                  # stops everything and deletes the data
```

Each worktree has its own backend, data, ports and emulator, so several can do this at once. `scripts/dev` alone lists the other commands, such as tapping on the emulator. A [stand-in](dev/world/README.md) answers instead of OpenStreetMap and the AI, so nothing is published, nothing costs money, and there is no real photo in it. A new phone in `shot` has the example photos, and is signed in as the made-up mapper "Developer", whose AI has read them. `ACCOUNT=none scripts/dev shot home.png` shows the same photos to someone without an account and without an AI, and `PHOTOS=none` leaves them out. Both work for the emulator, too, which gets the photos when the app is installed, and reads them itself. A ChatGPT plan can be connected as well, which is a stand-in. For a trial with a real plan and example data, `PINHOLE_OPENAI=real` in the environment of the build makes the app ask OpenAI itself. "Publish" works as well, and `scripts/dev log` shows what would have been published. Signing in works on the emulator with `phone full`.

`shot` can also tap before it takes the picture: `scripts/dev shot photo.png taps.json 9` plays the taps, such as `[{"t": 3, "type": "tap", "x": 200, "y": 170}]`, and takes it after nine seconds. `{"t": 4, "type": "file-dialog", "paths": ["/full/path.jpg"]}` picks photos after a tap on "Add photos". `THEME=dark scripts/dev shot home.png` shows the dark theme. `PINHOLE_LOCATION=52.5006,3.5002` says where the mapper is, next to the example shops. Without it, it is as if they did not allow that. `PINHOLE_NEWEST=0.2.999` offers this version as an update of the app, also in an app for the emulator that is built with it.

`scripts/dev ai unpaid` lets the stand-in refuse as with a reached spend cap, and `slow`, `down` and `well` do what they say. So waiting and stopping in the middle can be tried.

`scripts/dev osm answer_lost` publishes the next place and then ends the connection before the answer, `upload_lost` ends it before the upload, and `well` brings it back. `blocked`, `withdrawn`, `overtaken` and `down` are about the account, other mappers and the server. Pictures can also show someone without Pinhole AI (`ACCOUNT=osm`), or with Pinhole AI and without a permission to publish (`ACCOUNT=before`).

`scripts/dev offline` takes the connection away, also from the emulator, and `scripts/dev online` brings it back. Each picture starts with an empty phone, unless it has a name: `PHONE=anna scripts/dev shot home.png` keeps what the app saved for the next picture with that name. So to see what is left after a restart without a connection, take one picture before `offline` and one after it.

The emulator has a small Android, made for tests, which needs 3 GB of memory. It has no status bar, so everything is higher up than on a phone. Use `scripts/dev phone full` for what it lacks: notifications, signing in through the browser, and the space that the bars take. That one needs 4.5 GB. Each worktree has one emulator, and asking for the other Android replaces it, with all that was on it. Nobody has to be logged in at the desktop.

`scripts/dev trial` installs the app on a real phone that is connected by USB, as "Pinhole Trial" with a yellow icon. Android keeps it apart from the real app and its photos, so it also shows what someone sees who has just installed it. It asks this worktree's backend, and can reach no real service. Without the cable, it is as if there was no connection; running the command again brings it back and keeps its photos. `scripts/dev trial remove` deletes it with them, for a new start.

`phone` refuses to start an emulator when there is too little memory, and stops it after four hours. It needs Linux with systemd, Intel graphics, and the tools of [the phone app](#the-phone-app) with more Android packages, `emulator`, `system-images/android-36/aosp_atd/x86_64` and, for `full`, `system-images/android-36/google_apis/x86_64`, and the Rust target `x86_64-linux-android`.

## Run it for real

For your own installation, use the [AI Worker](worker/README.md#deploying) and the [site Worker](site/README.md#its-address). Set your own names and domains in their Cloudflare configurations, and point the site at your GitHub releases. The AI service is public and verifies the signing certificate of your app. There is no longer a separate service to install at home.

### The phone app

Install the tools, once:

```sh
cd app && mise trust && mise install
mise exec -- bash -c '$ANDROID_HOME/cmdline-tools/*/bin/android sdk install \
  platforms/android-36 build-tools/36.1.0 ndk/29.0.14206865 platform-tools'
mise exec -- rustup target add aarch64-linux-android
```

Installing the Android SDK means accepting Google's licence. Android only installs an update if it has the same signing key, so make one and keep a copy of it:

```sh
keytool -genkeypair -keystore ~/.config/pinhole/android.keystore -storepass android \
  -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname CN=Pinhole
```

[Releases](#releases) build the app with the addresses in `PINHOLE_SERVER` and `PINHOLE_AI`. Ordinary development builds accept only local addresses.

### Signing in with OpenStreetMap

People sign in on the phone, which publishes in their name without this service. On openstreetmap.org, under *My Settings → OAuth 2 applications*, there has to be an application. Redirect URI: `me.ascrazy.pinhole://openstreetmap`. Permissions: *read user preferences* and *modify the map*. Leave *confidential* unticked. Its client ID is `CLIENT_ID` in [the app](app/src/osm.rs).

### Pinhole AI

Everyone with our app can activate it, without an account or an invitation, and has a few photos for free on each phone. [How a phone is recognised, and what is kept about it](docs/activation.md). For that, set `APP_SIGNERS` to the certificate of the key that signs your app:

```sh
apksigner verify --print-certs pinhole.apk   # "certificate SHA-256 digest"
```

Reading photos and finding their places costs money. Each phone can spend `AI_BUDGET_PER_DEVICE`, by default $0.0125, which is enough for about ten photos. It does not renew. Once it is used up, new photos wait, and the app says so. Give a phone more while the service runs, by the code in its settings, and it goes on with the photos: within 15 seconds if the app is open, and otherwise once it is opened:

```sh
# Set PINHOLE_ADMIN_TOKEN in the environment first.
node worker/admin.ts https://pinhole-ai.example.org phones
node worker/admin.ts https://pinhole-ai.example.org give 1A2B-3C4D 0.50
node worker/admin.ts https://pinhole-ai.example.org forget-phone 1A2B-3C4D
```

Every request that costs something counts, whatever happens to the photo afterwards. [How it is counted](docs/data-model.md#budgets-for-the-ai).

**All phones together** can spend `AI_BUDGET_PER_DAY`, by default $1. Afterwards, all photos wait for the next day (UTC) without failing. Set a spend cap on the gateway in Cloudflare's dashboard as well. While that is reached, or while there are no credits, they wait in the same way. Each app asks again every five minutes while it is open.

Mappers can also sign in with ChatGPT in the app. [Their own plan](docs/reading.md#a-chatgpt-plan) then reads their photos, and costs you nothing.

### Releases

1. A push to `main` starts the checks. Next to them, GitHub builds both Workers and the phone app. If all of that works, it makes a release such as `v0.2.150`, as a draft, and its tag.
2. A computer that has the keys looks for a new draft every minute. It signs the app, deploys [Pinhole AI](worker/README.md), and only then publishes the release. The [download page](site/README.md) looks for the newest release whenever somebody opens it, so publishing is what offers the new app. So the app never asks an older Worker. Last, it uploads the pages, in case they changed.

The tag leads to a commit of its own, which `deploy/release-commit.sh` makes. It comes right after the commit on `main` and only writes the app's version into `app/AndroidManifest.xml`. On `main`, that file always has a placeholder, so **a pull request never changes the version**. The release's number counts all commits on `main`. The app has the number of the last change to the app, so an app that did not change keeps its version. A release that was skipped can leave a tag behind.

So a release holds exactly the programs that were deployed, with the settings of the Workers in their files. `release.json` says which version the app has. GitHub has neither the signing key nor a token for Cloudflare, and cannot start anything on that computer. The computer needs no copy of this repository. It only handles files, and runs nothing from a release.

If there are several drafts, for example because the computer was off, it takes the newest and deletes the others. If something fails, it tries again after 5, 15, 45 and 135 minutes, and then waits for the next release. It shows a notification after the second and after the last try. The repository's page on GitHub lists each try under *Deployments*.

On GitHub, set the variable `PINHOLE_SERVER` to the address of the download page, where the app gets its updates, and `PINHOLE_AI` to the address of Pinhole AI. The computer needs:

- [mise](https://mise.jdx.dev), `jq`, and `gh`, logged in with write access. After a restart, nothing happens before you log in, because `gh` cannot read its login earlier.
- The Android SDK's build tools and `android.keystore`, both from [the phone app](#the-phone-app).
- `~/.config/pinhole/deploy.env`, readable only by you (`chmod 600`). Create a token for Cloudflare under [*API Tokens*](https://dash.cloudflare.com/profile/api-tokens), with the permission *Workers Scripts: Edit* for the account. Deploy Pinhole AI once [by hand](worker/README.md#deploying) before, because its secrets are not in a release, and set up [the address of the pages](site/README.md#its-address):

```sh
PINHOLE_URL=https://pinhole.example.org   # the address of the pages
CLOUDFLARE_ACCOUNT_ID=...
CLOUDFLARE_API_TOKEN=...
```

Then run `deploy/auto/install.sh`. **Run it again after changing `deploy/auto`, `deploy/sign-app.sh` or `deploy/upload-worker.sh`**, because a release cannot change what runs on that computer.

```sh
journalctl --user -u pinhole-deploy -f                     # what it does
rm ~/.local/state/pinhole-deploy/tries-*                   # try the same release again
systemctl --user disable --now pinhole-deploy.timer        # stop deploying
```

To take a change back, revert it with a pull request. An older release is never deployed again, because what Pinhole AI has stored only moves forward.

### Backup

With `PINHOLE_ADMIN_TOKEN` set, run `node worker/admin.ts https://pinhole-ai.example.org backup phones.json`. Keep the file private. The `restore` command accepts it only while the Worker has no phones.

## Secrets

Keep these in the private [Worker settings file](worker/README.md#deploying), one per line.

```sh
CLOUDFLARE_ACCOUNT_ID=...
CLOUDFLARE_GATEWAY_ID=pinhole
CLOUDFLARE_AI_GATEWAY_TOKEN=...
```

The token needs only the *Individual AI Gateway Run* permission. Don't name it `CLOUDFLARE_API_TOKEN`: the Cloudflare CLI would use it instead of its own login.

## Secret scanning

After `mise install`, run `mise exec -- lefthook install` once per clone. Lefthook then runs TruffleHog offline on staged changes before committing and on outgoing commits before pushing. New branches scan their full history.

If blocked, review the added lines locally with `git diff --cached` or `git log -p` for outgoing commits. The hook hides scanner output because it may contain secrets. Move secrets to the ignored local file, then restage or rewrite the affected commits. Revoke and replace any leaked token immediately. Removing it from Git alone is insufficient.

## OpenStreetMap

Map data © [OpenStreetMap contributors](https://www.openstreetmap.org/copyright), available under the Open Database License. OpenStreetMap is a trademark of the OpenStreetMap Foundation, and is used with their permission. Pinhole is not endorsed by or affiliated with the OpenStreetMap Foundation. [How Pinhole follows OpenStreetMap's rules](docs/openstreetmap.md).

## License

The code is under the [MIT license](LICENSE). Data from OpenStreetMap, such as the opening hours in `app/core/tests` and `experiments/m0/fixtures`, stays under the Open Database License. The types of places in `app/src/presets.tsv` come from the [iD editor's presets](https://github.com/openstreetmap/id-tagging-schema), under the ISC license in that file. `scripts/update-presets.py` fetches newer ones.
