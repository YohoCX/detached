---
checked: 2026-12-23
covers:
  - crates/core/src/sessions/overlap.rs
  - crates/kernel/src/workset.rs
  - crates/app/src/sessions/mission.rs
---
# Session worktree overlap

## Purpose
The mission's first tab warns when worktrees of two live sessions of one local repository would conflict
on merge, naming the repository, the other session, the colliding files and their hunks.

## Public API
- `sessions::overlaps(core, session, repos)` checks a session against live sessions of every
  saved workspace; `repos` are the main checkouts of its usable members.
- `Overlap` holds the main checkout path, the peer session's name, its id and workspace (0.11.3
  sends only the name), the sorted paths, the
  `conflicts` (file and 1-based hunk lines) and a suggested `merge_order`, cleanest first.
- `kernel::workset::overlaps(cx, session)` is the resource for the mission's workspace scope.

## Flow
1. The tab holds an interest while the selected named session has repos.
2. Core reads all manifests, validating worktree registrations, and pairs usable members of the
   same main checkout (by real path).
3. A member's changed paths are its Git status plus the committed diff from the merge base of the
   saved comparison commit and HEAD; a rename counts both paths.
4. Each pair of member heads (a dirty worktree is first written to a temp commit) goes through
   `git merge-tree --write-tree` in temp objects; a clean merge gives no warning, a conflict
   gives its files and hunks. When merge-tree cannot run, the shared changed paths warn instead.
5. The resource reloads on window activation and polls every 5 s while held and the window is
   visible, which catches peers outside the workspace's watches.

## Gotchas
- A base saved as `origin/HEAD` that did not resolve falls back to Git's default comparison
  branch; if that fails too, the merge base with the recorded `base_sha`.
- Archived sessions and unusable members are skipped; two separate clones never overlap.
- Warnings are advisory: a clean worktree with committed overlap still shows the start actions.

## Tests
- `crates/core/src/sessions/overlap.rs`:
  `sandbox_three_branches_clean_same_file_and_real_conflict`,
  `merge_order_places_non_conflicting_leaves_before_a_conflict_hub`,
  `conflicts_include_commits_uncommitted_edits_and_renames_and_drop_on_archive`,
  `matching_paths_in_separate_repositories_do_not_overlap`.
- `crates/kernel/src/workset.rs`: `a_held_overlap_check_polls_the_other_sessions_worktree`.
- `crates/app/tests/person/panel.rs`: `a_mission_says_which_other_conflicts_with_it`.
  Run with `make check`.
