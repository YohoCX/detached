---
covers:
  - crates/core/src/watch.rs
  - crates/kernel/src/invalidate.rs
---
# core::watch

## Purpose
Watches listed Git directories, worktrees and explicitly held files through `notify`.
The kernel's `invalidate` turns batches of changes into status loads and watch errors into notices.

## Public API
- `Batch` holds changed repo paths, the subset whose refs moved, changed file paths and errors.
- `Watcher::new(on_batch)` (`crates/core/src/watch.rs:76`) starts a thread named `watch` that
  calls `on_batch` with changes or errors.
- `Watcher::set_with_files(repos, worktrees, files)` replaces the watched paths and rereads
  worktree excludes. The kernel calls it through `blocking::run`. `set(repos, worktrees)`
  supplies an empty set of files.

## Flow
1. Each serving kernel uses one watcher. `follow` combines local workspace and waiting-index
   watches with the repo and file interests from each connected client. Dropping a subscription
   removes its contribution. Each filesystem path remains watched while another source needs it.
2. `set` resolves each repo's `Dirs` (`crates/core/src/watch.rs:412`): the Git directory, the
   common directory (through `.git` file `gitdir:` and `commondir`) and `refs`. It watches the git
   and common directories non-recursively and `refs` recursively. `apply`
   (`crates/core/src/watch.rs:160`) adds and removes the watches that differ and queues errors.
3. When worktree roots or their `info/exclude` rules change, `walk` updates the worktree
   subscriptions. Each explicit file adds a watch on its nearest existing parent directory.
   The watcher combines these subscriptions with Git watches before applying the difference.
4. `run` (`crates/core/src/watch.rs:490`) takes the first event, gathers everything else that
   comes within `BATCH` (100 ms) and hands the lot to `Inner::mark`
   (`crates/core/src/watch.rs:237`).
5. `State::mark` marks a repo for `HEAD` or `index` in its Git
   directory, and marks its repo and refs for `packed-refs` or any non-`.lock` path under `refs`.
   Other paths mark the deepest matching active worktree using its ignore rules. Explicit file
   watches match the file and moves of its parent directories independently of those rules.
6. The kernel routes repo changes through `invalidate::status_in` in each affected scope. Ref and
   file changes publish scoped invalidations. Ref changes reach every subscriber to the affected
   workspace and refresh loaded branch names and held Council rounds. Council history uses the
   Git directory watches. Repeated watch errors are suppressed for the life of the watcher.
7. Window activation sets the watcher again (`crates/kernel/src/invalidate.rs:332`), which
   rereads the excludes. A watch the OS dropped while the set still lists it stays gone: `apply`
   changes nothing when the sets match.

## Gotchas
- macOS subscribes recursively to the outermost active roots. Linux shares a directory budget
  across roots (10,000 entries, 50 in tests) and skips trees that exceed the remaining budget.
  Windows uses its recursive workspace folder watches so worktree directories can still be moved.
  A standalone worktree outside these folders refreshes on activation or rescan
  (`crates/core/src/watch.rs:190`).
- `Access` events are skipped because inotify reports reads and core's
  own status opens `HEAD`. A status run must not mark its repo again.
- Git writes `X.lock` under `refs` and renames it over the ref. The watcher skips lock events.
- Repo watches skip Detached's own files. These are `detached/` in the Git or
  common directory, and `.detached/<kind>/.detached-trash` in the worktree. Paths with a `.git`
  component inside the worktree are skipped too.
- Ignore rules follow git: the global excludes, `info/exclude`, and each directory's `.gitignore`,
  read lazily and cached. The deepest rule wins. A changed
  `.gitignore` clears the cache; a changed `info/exclude` is only seen on the next `set`.
- A rescan event (the OS dropped events) marks every repo near its paths, or all repos when it has
  none, unless Git ignores the path.
- On Linux, inotify drops watches on removed or renamed paths. A new directory or a `.gitignore`
  change queues one background walk. `setup` keeps walks and `set` from interleaving.
- The watcher skips directory modification events that Windows emits when a child changes.
- Paths are canonical, and on Windows lose the `\\?\` prefix (`crates/core/src/watch.rs`), to
  match the paths events carry.
- macOS restarts its FSEvents stream when subscriptions change. A change during that gap may
  require a rescan. On Windows, notify can miss buffer overflows or lose a watch after an error.
- The thread holds the watcher weakly and exits once the `Watcher` is dropped.

## Tests
Unit tests in `crates/core/src/watch.rs`, on real repos in a `Sandbox`. The helper `T::after`
commits in a `control` repo and waits for its ref, so each check sees exactly what its step marked.
- `trash_filter_is_limited_to_store_roots`, `detached_events_mark_nothing_in_main_and_linked_worktrees`:
  the filter of Detached's own paths, by `State::mark` and `dropped` directly.
- `three_commits_in_a_row_each_arrive_in_their_repo_alone`.
- `a_linked_worktree_commit_marks_it_and_a_ref_moved_in_the_main_repo_marks_both`.
- `git_gc_and_a_packed_branch_deleted_rewrite_packed_refs_and_mark_the_refs`.
- `a_repo_whose_git_file_points_elsewhere_is_watched`: `--separate-git-dir`.
- `an_index_lock_and_cores_own_status_mark_nothing`.
- `the_current_worktree_marks_a_save_and_a_new_directory_but_no_ignored_write`: nested
  `.gitignore`, new directories, a changed ignore file.
- `a_tracked_lock_file_marks_and_directories_made_again_are_watched_again`.
- `events_the_os_dropped_mark_the_repos_near_them_unless_git_ignores_them`.
- `the_excludes_are_read_again_on_each_set_and_a_change_walks_again`.
- `switching_the_current_repo_moves_the_worktree_watch`.
- `overlapping_active_worktrees_use_the_deeper_roots_ignores_and_switch_together` exercises
  nested roots, per-worktree ignore rules and replacement of the active set.
- `a_worktree_over_the_cap_is_not_watched_and_its_git_directory_is` (Linux only).
- `folders_renamed_moved_and_deleted_under_live_watches`: renames, deletes, branch switches and
  worktree removal under live watches, for Windows.
- A missing watch path delivers an error without a change event. Kernel tests cover warning
  deduplication, and `crates/app/tests/repos.rs` checks that the warning appears in the window.
- `an_explicit_file_watch_reports_ignored_saves_and_shares_the_worktree_watch` covers atomic
  replacement of an ignored file and retention of an overlapping worktree watch.

The kernel's path from event to status is covered by
`the_watcher_follows_the_current_repo_and_a_commit_anywhere` and
`a_branch_made_outside_shows_in_the_branch_list` in `crates/kernel/src/workspace.rs`.
`host_edits_reload_two_clients_and_closing_one_preserves_the_other_watch` in
`crates/kernel/src/invalidate.rs` covers the loopback host, reconnect and watcher cleanup.
