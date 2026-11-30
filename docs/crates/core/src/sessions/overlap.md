---
covers:
  - crates/core/src/sessions/overlap.rs
  - crates/kernel/src/workset.rs
  - crates/app/src/sessions/overview.rs
---
# Session worktree overlap

## Purpose
The session room warns when worktrees in two live sessions change the same file in a local
repository. Each warning names the repository, the other session and their shared paths.

## Public API
- `sessions::overlaps(core, session, repos)` checks a named session against peers in saved workspaces.
  It takes the main checkout paths of the session's repositories and returns `Result<Vec<Overlap>>`.
- `Overlap` carries the main checkout path, the peer session's name and the sorted shared paths.
- `kernel::workset::overlaps(cx, session)` returns the resource scoped to the room's workspace.

## Flow
1. The room takes an interest when the selected named session has usable worktrees.
2. The named loader queries the workspace's machine. Core validates the sessions' worktree
   registrations and compares usable members of the same local
   repository. It combines Git status paths with the committed diff from the merge base of the
   saved comparison commit and the worktree's HEAD. It includes both paths of a rename
   (`crates/core/src/sessions/overlap.rs:66`).
3. The resource reloads on window activation and polls every five seconds while held and visible.
   Polling covers peers outside the current workspace's watches (`crates/kernel/src/workset.rs:16`).

## Gotchas
- If the default remote head was unavailable when the base was saved, overlap uses Git's default
  comparison branch. If comparison still fails, it tries the recorded checkout SHA.
- Archived sessions and unavailable worktrees are skipped. Matches are by path within one local
  repository, so two separate clones do not produce a warning.
- Warnings are advisory. A clean worktree with committed overlap still shows the start actions.

## Tests
- Core tests in `crates/core/src/sessions/overlap.rs` cover cross-workspace peers, commits, staged
  and untracked files, rename paths, archive and separate clones.
- The kernel test in `crates/kernel/src/workset.rs` drives the poll with GPUI's clock. The UI test in
  `crates/app/tests/sessions.rs` checks the warning for clean worktrees with overlapping commits.
