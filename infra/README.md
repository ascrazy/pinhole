# The builder

A virtual machine on the computer at home that runs the jobs of GitHub Actions: the [checks](../.github/workflows/check.yml) of pull requests, and [releases](../.github/workflows/release.yml). It is Ubuntu 24.04 in [Incus](https://linuxcontainers.org/incus/). Production is not here, but [on Fly.io](../README.md#on-flyio).

| File | Contents |
| --- | --- |
| `apply` | The commands below |
| `incus.yaml`, `internet-only.yaml` | Incus, and what the machine may reach |
| `builder.yaml` | Everything inside the machine |

## What it can do

It reaches the internet, but nothing at home, on this computer or on Tailscale. It has at most 8 CPUs, 10 GB of memory and 80 GB of disk.

Inside are two runners, each with a Linux user of its own. Neither can read the other's files or become root.

- **`check`** runs what any branch of this repository asks for, so it has no secrets. It refuses pull requests from forks.
- **`release`** has the signing key and the token for Fly.io. It refuses every job except `release.yml` on `main`.

The machine itself decides what to refuse, so nobody can change that by editing a workflow.

The keys are not on GitHub, because there every branch could read them: private repositories only get protected secrets in a paid plan. What this does not protect against is code that is already on `main`. A release runs it, together with all its dependencies, next to the keys.

## Create it

You need Ubuntu, [`gh`](https://cli.github.com) logged in as an admin of the repository, and your password for `sudo`.

```sh
infra/apply host      # once: installs Incus and makes the network
infra/apply builder   # makes the machine, in about a minute
```

Now it can check. To release, it also needs two files in `~/.config/osm-companion/`:

- `android.keystore`, the [signing key of the phone app](../README.md#the-phone-app).
- `release.env`, readable only by you (`chmod 600`). Create the token on the app's page on Fly.io, under *Tokens*. It can only change that one app. Give it an expiry date, and keep the quotes, because it contains a space.

```sh
FLY_APP=<app>
FLY_API_TOKEN='FlyV1 ...'
```

`infra/apply keys` copies both to the machine. Run it again after changing one, for example when the token expires.

## Look after it

It installs security updates by itself and restarts at 04:30 UTC if they need it. It starts together with the computer. While the computer is off, jobs wait, and GitHub gives up on them after a day.

```sh
infra/apply status
sudo incus exec builder -- bash   # a shell inside
```

**Renew** it with `infra/apply builder`, which deletes it and makes a new one, with the keys. Do that after changing `builder.yaml`, when something is odd, or when the computer was off for two weeks, because GitHub then forgets the runners. Nothing is lost except compiled dependencies, so the next jobs take longer.

**Remove** it with `infra/apply remove`, which also removes the runners from GitHub. Incus itself stays. To remove that too:

```sh
sudo incus network delete builder
sudo incus network acl delete internet-only
sudo apt purge incus && sudo apt autoremove
```
