# Agent instructions

## Git workflow

For now, we use trunk-based development.

- Commit to `main` and push to `origin/main`. Do not create feature branches or pull requests.
- The only exception is coordinating subagents that each work in their own isolated worktree. They may use short-lived branches. The coordinator merges those into `main`, pushes, and deletes them.
