# Agent instructions

## Git workflow

Before making changes, run `git worktree list` to identify where the session started. The first entry is the primary checkout; the others are linked worktrees.

- **Linked worktree:** Stay in that worktree. Commit to its branch, push the branch, and open a pull request targeting `main`. Share the PR link and leave it open for review. Never push to `main` or switch to the primary checkout to land the changes.
- **Primary checkout:** When working directly on `main`, commit to `main` and push to `origin/main`.
- **Coordinating subagents:** Integrate their work into the coordinator's branch and follow the workflow for the checkout where the coordinator started.

## Several at once

Other agents work in other worktrees at the same time, on the same computer.

- Try things out with `scripts/dev` (see "Trying things out" in README.md), and nothing else: it keeps worktrees apart and cannot reach production. Prefer `shot` to an emulator. Run `scripts/dev down` when you are done.
- Never stop or change what belongs to another worktree. Call `adb` only through `scripts/dev adb`, and never `adb kill-server`.
- All worktrees share the stash, so commit instead of using `git stash`.
- Before a pull request is merged, merge `main` into it and let the checks run again, because two changes that work alone can break together.

## Database migrations

- Create one with `scripts/new-migration.sh <what_it_does>`. It is named after the current time, so nobody has to agree on numbers. Never make up a time, and never rename or change a migration that is on `main`.
- Migrations can reach `main` in another order than their times. That needs no renaming, unless `scripts/check-migrations.sh` says that the order changes the schema. It compares schemas only, so if a migration changes rows, check yourself that it also works after those that `main` got in the meantime.

## SQL

- After changing a query in `src/store/` or a migration, **and after every merge of `main`**, run `scripts/update-queries.sh` and commit `.sqlx/`. Never edit or merge the files in it by hand. See "Changing SQL" in README.md.
- Use `sqlx::query!` and its variants, not `sqlx::query()`, unless SQLx cannot check the statement.

## Releases

**Every push to `main` goes to production by itself**, a few minutes later, if the checks pass. Production has real data and publishes to OpenStreetMap in the names of real people. So:

- Only push or merge to `main` what the user wants to be live. If a change needs something first, such as a setting or a secret on Fly.io, say so in the pull request and before merging.
- Don't run `deploy/fly/deploy.sh` for production by hand, unless the user asks for it. For tests, use a temporary app on Fly.io and delete it afterwards.
- To take a change back, revert it on `main`.
- The computer that deploys runs copies of `deploy/auto`, `deploy/sign-app.sh` and `deploy/fly/upload.sh`. A change to them only counts there after the user, or you with their consent, runs `deploy/auto/install.sh` from `main`.
