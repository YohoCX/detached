---
covers:
  - crates/core/src/watch.rs
  - crates/kernel/src/invalidate.rs
---
# core::watch

## Purpose
Watches every listed repo's git directories and the active scope's worktrees through `notify`.
The kernel's `invalidate` turns batches of changes into status loads and watch errors into notices.

## Public API
- `Batch` (`crates/core/src/watch.rs:26`) holds changed repo paths, the subset whose refs moved,
  and watch errors.
- `Watcher::new(on_batch)` (`crates/core/src/watch.rs:77`) starts a thread named `watch` that
  calls `on_batch` with changes or errors.
- `Watcher::set(repos, worktrees)` replaces the set of listed Git directories and active worktrees
  and rereads their excludes. The kernel calls it through `blocking::run` (`crates/core/src/watch.rs:96`).

## Flow
1. The kernel starts one watcher at launch. `follow` applies one set at a time and checks the
   local backing workspace and session after each update. Git directory watches include the
   checkouts held by the waiting index. Worktree file watches follow the local session's checkouts
   (`crates/kernel/src/invalidate.rs`).
2. `set` resolves each repo's `Dirs` (`crates/core/src/watch.rs:349`): the git directory, the
   common directory (through `.git` file `gitdir:` and `commondir`) and `refs`. It watches the git
   and common directories non-recursively and `refs` recursively. `apply`
   (`crates/core/src/watch.rs:146`) adds and removes the watches that differ and queues errors.
3. When the selected roots or their `info/exclude` rules change, `walk` updates filesystem
   subscriptions (`crates/core/src/watch.rs:176`).
4. `run` (`crates/core/src/watch.rs:427`) takes the first event, gathers everything else that
   comes within `BATCH` (100 ms) and hands the lot to `Inner::mark`
   (`crates/core/src/watch.rs:199`).
5. `State::mark` (`crates/core/src/watch.rs:283`) marks a repo for `HEAD` or `index` in its git
   directory, and marks its repo and refs for `packed-refs` or any non-`.lock` path under `refs`.
   Other paths mark the deepest matching active worktree, using that worktree's ignore rules.
6. The kernel's `changed` calls `invalidate::status` for each repo. Ref changes also refresh held
   Council rounds and loaded branch names. Each batch of new watch errors produces one warning,
   and repeated errors are suppressed for the life of the watcher (`crates/kernel/src/invalidate.rs:432`).
7. Window activation sets the watcher again (`crates/kernel/src/invalidate.rs:292`), which
   rereads the excludes. A watch the OS dropped while the set still lists it stays gone: `apply`
   changes nothing when the sets match (`crates/core/src/watch.rs:146`).

## Gotchas
- macOS subscribes recursively to the outermost active roots. Linux shares a directory budget
  across roots (10,000 entries, 50 in tests) and skips trees that exceed the remaining budget.
  Windows uses its recursive workspace folder watches so worktree directories can still be moved.
  A standalone worktree outside these folders refreshes on activation or rescan
  (`crates/core/src/watch.rs:176`).
- `Access` events are skipped (`crates/core/src/watch.rs:199`): inotify reports reads, and core's
  own status opens `HEAD`. A status run must not mark its repo again.
- `X.lock` under `refs` is skipped: git writes the lock and renames it over the ref
  (`crates/core/src/watch.rs:283`). `index.lock` matches neither rule.
- Detached's own files mark nothing (`crates/core/src/watch.rs:267`): `detached/` in the git or
  common directory, and `.detached/<kind>/.detached-trash` in the worktree. Paths with a `.git`
  component inside the worktree are skipped too.
- Ignore rules follow git: the global excludes, `info/exclude`, and each directory's `.gitignore`,
  read lazily and cached; the deepest rule wins (`crates/core/src/watch.rs:393`). A changed
  `.gitignore` clears the cache; a changed `info/exclude` is only seen on the next `set`.
- A rescan event (the OS dropped events) marks every repo near its paths, or all repos when it has
  none, unless git ignores the path (`crates/core/src/watch.rs:248`).
- Linux: a removed or renamed path drops its watches, since inotify drops them
  (`crates/core/src/watch.rs:283`); a new directory or a `.gitignore` change queues one background
  walk (`crates/core/src/watch.rs:199`). `setup` keeps walks and `set` from interleaving.
- Windows reports a directory modified when a child changes; such directory events are ignored
  (`crates/core/src/watch.rs:283`).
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

The kernel's path from event to status: `the_watcher_follows_the_current_repo_and_a_commit_anywhere`
and `a_branch_made_outside_shows_in_the_branch_list` in `crates/kernel/src/workspace.rs:473`.
