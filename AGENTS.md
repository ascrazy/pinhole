# Agent instructions

## Git workflow

Before making changes, run `git worktree list` to identify where the session started. The first entry is the primary checkout; the others are linked worktrees.

- **Linked worktree:** Stay in that worktree. Commit to its branch, push the branch, and open a pull request targeting `main`. Share the PR link and leave it open for review. Never push to `main` or switch to the primary checkout to land the changes.
- **Primary checkout:** When working directly on `main`, commit to `main` and push to `origin/main`.
- **Coordinating subagents:** Integrate their work into the coordinator's branch and follow the workflow for the checkout where the coordinator started.

## Releases

Merging to `main` does not release. Production changes only when someone runs `deploy/fly/deploy.sh` for it, and it publishes to OpenStreetMap in the names of real people. So only release when the user asks for it, and only from the primary checkout, on a clean `main` that equals `origin/main`. For tests, use a temporary app on Fly.io and delete it afterwards.
