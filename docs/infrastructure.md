# Infrastructure

Where everything runs, and what talks to what. How to set it up is in the [README](../README.md#run-it-for-real).

## When someone uses it

![The phone app only talks to the backend on Fly.io. The backend asks AI models and OpenStreetMap, and sends the finished edits.](infrastructure/in-use.svg)

The phone app only talks to the backend. Everything else, from AI to sending the edits, happens there. The arrows show where data goes; answers to the four servers on the right are left out.

- **Backend and disk belong together.** The disk is on one computer at Fly.io, so there can only be one backend, and it can only run on that computer.
- **It sleeps** after five minutes without a request, once nothing is left to do. The next request wakes it.
- **Only Cloudflare gets the photos.** It passes them to the AI models that [the settings](../osm-companion.example.toml) name. Overpass gets rounded positions, and the tile server the part of the map on the screen.

## From a push to production

![GitHub checks and builds a draft release. The PC signs the app, publishes the release and deploys it to Fly.io, where the phone gets the new app.](infrastructure/release.svg)

Each arrow between the areas starts at whoever makes the contact. None points at the PC, so GitHub cannot start anything next to the keys. Pull requests only get the tests, lint and migrations. [More about releases](../README.md#releases)

## Where the secrets are

| Secret | Where it is | What for |
| --- | --- | --- |
| Signing key of the app | PC, `~/.config/osm-companion/android.keystore` | Android only installs updates with the same signature. Without it, everyone has to install the app again |
| Fly.io token | PC, `~/.config/osm-companion/deploy.env` | Deploys this one app |
| GitHub login | PC, in the keyring | Finishes and publishes releases |
| Cloudflare token | Fly.io, as a secret | Reads photos |
| Mappers' tokens for OpenStreetMap | Database, encrypted | Send edits in their names |
| Key for those tokens | Disk, `token-key`, not in backups of the database | Without it, everyone signs in again |

GitHub has none of them. It only knows the address of the backend, which is in the public app anyway.

## If something is down

| What | Then |
| --- | --- |
| The PC is off, or nobody is logged in | Releases wait as drafts. The app keeps working |
| Fly.io has no room on the computer with the disk | A release is tried again for about three hours, and the old version keeps running. If the backend was asleep, it may not wake up before there is room |
| The backend | Photos wait on the phone |
| Cloudflare or OpenStreetMap | Reading or sending is tried again for almost nine hours. After that, the app shows what failed, and the mapper can try it again |

The pictures are plain SVG files. Change them together with what they show.
