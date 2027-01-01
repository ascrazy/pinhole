# Agent instructions

## Git workflow

Before making changes, run `git worktree list` to identify where the session started. The first entry is the primary checkout; the others are linked worktrees.

- **Linked worktree:** Stay in that worktree. Commit to its branch, push the branch, and open a pull request targeting `main`. Share the PR link and leave it open for review. Never push to `main` or switch to the primary checkout to land the changes.
- **Primary checkout:** Make a branch from `origin/main`, push it, and open a pull request in the same way. GitHub refuses pushes to `main`, and merges only when the checks have passed.
- **Coordinating subagents:** Integrate their work into the coordinator's branch and follow the workflow for the checkout where the coordinator started.

## Several at once

Other agents work in other worktrees at the same time, on the same computer.

- Try things out with `scripts/dev` (see "Trying things out" in README.md), and nothing else: it keeps worktrees apart and cannot reach production. Prefer `shot` to an emulator. Run `scripts/dev down` when you are done.
- Never stop or change what belongs to another worktree. Call `adb` only through `scripts/dev adb`, and never `adb kill-server`.
- All worktrees share the stash, so commit instead of using `git stash`.
- Before a pull request is merged, merge `main` into it and let the checks run again, because two changes that work alone can break together.

## Screenshots in pull requests

**A pull request that changes how the phone app looks must show it in pictures**, however small the change is: layout, colours, icons, words, or a new state or message. Describing it, or writing that you looked at pictures, is not enough. If a change in `app/` or the backend should not be visible, say so in the pull request.

- Show every screen and state that changes, before and after, side by side in a table. Something new only needs "after". If many change in the same way, show the most typical ones and list the others.
- Take "before" first, before you change any code: `mkdir -p target/shots && scripts/dev shot target/shots/before.png`. Use the same taps, time and size for "after".
- If colours change, show the dark theme as well, with `THEME=dark scripts/dev shot <out.png>`.
- Only show example data from `scripts/dev`, never real photos, accounts or places.
- Look at each picture before attaching it: it must show the change, and not a loading screen.
- Don't commit the pictures. Refer to them in the description, and `gh` uploads them. This also works with `gh pr edit`:

  ```sh
  # target/shots/body.md has: | ![Before](./before.png) | ![After](./after.png) |
  gh pr create --base main --title "..." --body-file target/shots/body.md \
    --attach target/shots/before.png --attach target/shots/after.png
  ```

- Afterwards, check with `gh pr view --json body` that the description has links to GitHub instead of file names.
- If the look changes again during review, replace the pictures.
- If you cannot take a picture of something, name it in the pull request and say why. Don't leave it out silently.

## Database migrations

- Create one with `scripts/new-migration.sh <what_it_does>`. It is named after the current time, so nobody has to agree on numbers. Never make up a time, and never rename or change a migration that is on `main`.
- Migrations can reach `main` in another order than their times. That needs no renaming, unless `scripts/check-migrations.sh` says that the order changes the schema. It compares schemas only, so if a migration changes rows, check yourself that it also works after those that `main` got in the meantime.

## SQL

- After changing a query in `server/src/store/` or a migration, **and after every merge of `main`**, run `scripts/update-queries.sh` and commit `server/.sqlx/`. Never edit or merge the files in it by hand. See "Changing SQL" in README.md.
- Use `sqlx::query!` and its variants, not `sqlx::query()`, unless SQLx cannot check the statement.

## Releases

**Everything that is merged to `main` goes to production by itself**, a few minutes later, if the checks pass. Production has real data and publishes to OpenStreetMap in the names of real people. So:

- Only merge what the user wants to be live. If a change needs something first, such as a setting or a secret at Cloudflare, say so in the pull request and before merging.
- Production is two Cloudflare Workers: `pinhole-ai` (`worker/`) and `pinhole-site` (`site/worker/`). Don't deploy them by hand, unless the user asks for it. For tests, use a temporary Worker at `workers.dev` and delete it afterwards.
- Never change the version in `app/AndroidManifest.xml`. It is a placeholder, and each release writes the real one into the commit of its tag.
- To take a change back, revert it with a pull request.
- The computer that deploys runs copies of `deploy/auto`, `deploy/sign-app.sh` and `deploy/upload-worker.sh`. A change to them only counts there after the user, or you with their consent, runs `deploy/auto/install.sh` from `main`.
