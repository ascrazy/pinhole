# Pinhole AI on Cloudflare Workers

Does the same for phones as [the server on Fly.io](../server), with the same addresses and answers, so an app cannot tell them apart. It is at `pinhole-ai.ascrazy.me`, and [releases](../README.md#releases) deploy it. The app asks it since the release after 0.2.164. Older ones ask at `pinhole.ascrazy.me/api/`, and [a route](../site/README.md#its-address) leads that here as well.

|                                      |                                                                                                                                |
| ------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------ |
| [index.ts](src/index.ts)             | The addresses that phones know                                                                                                 |
| [ledger.ts](src/ledger.ts)           | A Durable Object, of which there is one. It remembers phones, what they have spent, and answers that they have not fetched yet |
| [asker.ts](src/asker.ts)             | A Durable Object for each question. It asks the AI, and goes on if the phone is gone. It stores nothing                        |
| [question.ts](src/question.ts)       | Which questions we pay for, as in `server/src/form.rs`                                                                         |
| [attestation.ts](src/attestation.ts) | [Which phones may use it](../docs/activation.md)                                                                               |

What differs from the server on Fly.io:

- **No pages.** `/` leads to the landing page at `pinhole.ascrazy.me`, which [another Worker](../site/README.md#the-worker) serves.
- **A question with a field twice** is accepted. Only the one that was checked goes on to the AI.
- **If the AI cannot be reached at all**, the phone is charged for the question. A Worker does not hear whether it arrived.
- **Backups:** Cloudflare can take the database back to any moment of the last 30 days. `admin.ts backup` saves the phones and what they have spent in a file.
- It is always public. There is no list of devices that may connect.

## Trying it out

`SERVER=worker scripts/dev up` starts it instead of the other server. Everything else in `scripts/dev` works as before. In this folder, `npm test` runs the tests in Cloudflare's own runtime, and `npm run check` looks for mistakes.

`test/data/questions.json` has questions as the app writes them. `app/ai/tests/questions.rs` fails if they are old, and says how to update them.

## Deploying

Releases do it by themselves. By hand, it is only for the first time and for new secrets, which a release does not have:

1. Once, sign in with only the permissions that this needs:

   ```sh
   cf auth create pinhole-workers --no-browser --scopes workers-scripts.write workers-tail.read \
       workers-observability.read workers-observability-telemetry.write account-settings.read user-details.read
   ```

2. Once, write `~/.config/pinhole/worker.env`, readable only by you (`chmod 600`): the three `CLOUDFLARE_` values from [the README](../README.md#secrets), and `ADMIN_TOKEN`, made with `openssl rand -hex 32`.
3. `mise exec -- worker/deploy.sh`

[admin.ts](admin.ts) lists phones and changes their budgets: `PINHOLE_ADMIN_TOKEN=… node worker/admin.ts <address> phones`. Without a command, it says what else it can do.

## What the free plan allows

Measured on 2026-12-31, on the free plan, with photos of 0.3 to 5.3 MB: the Worker itself computes for 0 to 2 ms per request, of the 10 ms that it may. Unpacking and checking a photo happens in `Asker`, and takes 12 to 45 ms for ordinary photos and 106 ms for the largest. Durable Objects may take 30 seconds. So keep heavy work out of `index.ts`.

Beyond the daily allowance (100,000 requests, and as many to Durable Objects), Cloudflare answers with errors until midnight UTC. It does not charge for more. What the AI costs is limited by `AI_BUDGET_PER_DAY`.

## Phones that used the server on Fly.io

A phone that the Worker does not know sees Pinhole AI turned off, and can activate it again with a new budget. To spare it that, copy the phones **before** it gets an app that asks here: make a copy with `pinhole backup`, and take it over with `admin.ts restore <pinhole.db>`. That only works while the Worker knows no phones.

Both servers count on their own. As long as phones can still ask the one on Fly.io, all of them together can spend `AI_BUDGET_PER_DAY` twice.
