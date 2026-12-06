---
checked: 2026-12-07
covers:
  - crates/core/src/sessions/overlap.rs
  - crates/kernel/src/workset.rs
  - crates/app/src/sessions/overview.rs
---
# Session worktree overlap

## Purpose
The session room warns when worktrees of two live sessions change the same file of one local
repository, naming the repository, the other session and the shared paths.

## Public API
- `sessions::overlaps(core, session, repos)` checks a session against live sessions of every
  saved workspace; `repos` are the main checkouts of its usable members.
- `Overlap` holds the main checkout path, the peer session's name and the sorted shared paths.
- `kernel::workset::overlaps(cx, session)` is the resource for the room's workspace scope.

## Flow
1. The room holds an interest while the selected named session has repos.
2. Core reads all manifests, validating worktree registrations, and pairs usable members of the
   same main checkout (by real path).
3. A member's changed paths are its Git status plus the committed diff from the merge base of the
   saved comparison commit and HEAD; a rename counts both paths.
4. The resource reloads on window activation and polls every 5 s while held and the window is
   visible, which catches peers outside the workspace's watches.

## Gotchas
- A base saved as `origin/HEAD` that did not resolve falls back to Git's default comparison
  branch; if that fails too, the merge base with the recorded `base_sha`.
- Archived sessions and unusable members are skipped; two separate clones never overlap.
- Warnings are advisory: a clean worktree with committed overlap still shows the start actions.

## Tests
- `crates/core/src/sessions/overlap.rs`:
  `shared_paths_include_commits_edits_and_both_ends_of_a_rename`,
  `matching_paths_in_separate_repositories_do_not_overlap`.
- `crates/kernel/src/workset.rs`: `a_held_overlap_check_polls_the_other_sessions_worktree`.
- `crates/app/tests/sessions.rs`: `overview_warns_about_overlapping_commits_in_clean_worktrees`.
  Run with `make check`.
