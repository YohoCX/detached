# Write: managed worktrees and their recipe

2026-11-12, accepted by the owner on 2026-11-16.

- `git worktree add` and `remove` with hooks off, under `<folder>/worktrees/<repo>/<branch>` for a
  workspace folder that holds repos, as `wt` does, or `<data>/worktrees/<repo>-<hash>/<branch>`
  when the folder is itself the repo. The sidebar finds them through `git worktree list`.
- The recipe copies ignored files (`.env`, `.env.local`) at mode 0600 and runs its install and
  teardown commands. Remove keeps the branch.
- An untrusted Council subject gets no Fix, so no worktree
  ([2026-11-12-untrusted-read-only.md](2026-11-12-untrusted-read-only.md)).
- Why: Fix, sessions and the owner's parallel work get their own trees, as `wt` gives them.

Rejected: symlinks, which need privilege on Windows; edits to the shared `info/exclude`, which
would also hide paths in the main checkout, so a copy of a file the repo does not ignore is
refused instead.
