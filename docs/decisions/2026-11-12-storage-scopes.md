# Where agent data lives, and Share or Make local

2026-11-12, the owner, after looking at `~/.agents` and `wt`; the move accepted on 2026-11-16.

- Three scopes: personal, in the app's config directory; local to a repo, in
  `<git common dir>/detached/local/`; shared with the repo's team, in `<repo>/.detached/`.
- A per-repo toggle per kind (skills, Council roles and modes, the project profile, the worktree
  recipe, process definitions) and per item: Share moves the file into `<repo>/.detached/`, Make
  local moves it back. The move shows in Changes; Detached commits nothing. Run records are always
  local.
- Why: the owner decides what a team sees. Records in the git directory follow every linked
  worktree and stay out of the working tree.

Rejected: `.revmux/`-style folders in the working tree, symlinked into worktrees; Detached
committing anything itself.
