# Agent instructions

## Git workflow

Before making changes, run `git worktree list` to identify where the session started. The first entry is the primary checkout; the others are linked worktrees.

- **Linked worktree:** Stay in that worktree. Commit to its branch, push the branch, and open a pull request targeting `main`. Share the PR link and leave it open for review. Never push to `main` or switch to the primary checkout to land the changes.
- **Primary checkout:** When working directly on `main`, commit to `main` and push to `origin/main`.
- **Coordinating subagents:** Integrate their work into the coordinator's branch and follow the workflow for the checkout where the coordinator started.
