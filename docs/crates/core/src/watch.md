---
checked: 2026-12-07
covers:
  - crates/core/src/watch.rs
  - crates/kernel/src/invalidate.rs
---
# core::watch

## Purpose

Watches Git directories, working trees and single files through `notify` and reports changes in
batches. The kernel's `invalidate` is the one place that decides what is stale: it turns batches,
job ends, writes, rescans and window activation into status loads and resource inputs.

## Public API

- `Batch { repos, refs, files, errors }`: changed repos, those whose refs moved, watched files
  that changed, watch errors.
- `Watcher::new(on_batch)` starts a `watch` thread; `on_batch` runs there.
- `Watcher::set_with_files(repos, worktrees, files)` replaces the watched set and rereads
  worktree excludes; `set(repos, worktrees)` watches no files. Blocking: call via `blocking::run`.
- `invalidate::status`/`status_in` reload a checkout's status; `rescan` relists folders and
  loads every status; `activated`/`deactivated`/`set_visible` follow the window; `watch` starts
  the kernel's watcher; `watching` says whether it matches the workspace now.

## Flow

1. One watcher per serving kernel. `follow` builds the wanted set: git watches for the local
   workspace's repos, waiting-index checkouts and every connected client's repos; worktree
   watches only for local session members and repos a view holds; files a view holds.
2. Per repo, `Dirs` resolves the git dir, the common dir (`.git` file `gitdir:`, `commondir`) and
   `refs`: git and common non-recursive, `refs` recursive. `apply` changes only the difference.
3. Worktree roots get watched directory by directory on Linux (`walk`), recursively at the
   outermost root on macOS. A file watch sits on its nearest existing parent directory.
4. `run` gathers events within `BATCH` (100 ms) of the first and `mark`s them: `HEAD` or `index`
   in a git dir marks the repo; `packed-refs` or a non-`.lock` path under `refs` marks repo and
   refs; other paths mark the deepest active worktree unless Git ignores them; a held file is
   marked on its own change or a move of a parent, ignore rules aside.
5. `changed` maps paths back to each scope that wants them: repos go to `status_in`, refs to
   `refs` (branch names and `On::Refs` resources), files to `publish(On::File)`.
6. `status_in` coalesces: calls during a load queue one more, and an older load's result is
   rejected. Every finished Activity op also invalidates its repo.
7. `activated` reloads statuses loaded before the window last lost focus, reloads resources older
   than their policy, and sets the watcher again, rereading excludes. A watch the OS dropped
   while the set still lists it stays gone: `apply` does nothing when the sets match.

## Gotchas

- Linux shares a 10,000-directory budget (50 in tests); a worktree over it is skipped, its git
  dir still watched. A new directory or `.gitignore` change queues one background walk; `setup`
  keeps walks and `set` from interleaving. inotify drops watches on removed or renamed paths.
- `Access` events are skipped: inotify reports reads, and core's own status opens `HEAD`.
- Detached's own files mark nothing: `detached/` in the git or common dir,
  `.detached/<kind>/.detached-trash` in the worktree, and any `.git` component inside a worktree.
- Ignore rules follow Git (global excludes, `info/exclude`, each directory's `.gitignore`, read
  lazily, deepest wins). A changed `.gitignore` clears the cache; `info/exclude` is reread on `set`.
- A rescan event marks every repo near its paths (all repos without paths) unless Git ignores it.
- Paths are canonical to match what events carry. macOS restarts FSEvents when subscriptions
  change, so a change in that gap may need a rescan.
- Windows watches each repo's folder recursively (plus any uncovered worktree root) so folders can still be renamed.
- Each watch error raises one "File watching is incomplete" notice for the watcher's life.
- The thread holds the watcher weakly and exits once the `Watcher` drops.

## Tests

- `crates/core/src/watch.rs` on real repos in a `Sandbox`; `T::after` commits in a `control`
  repo and waits for it, so each check sees only its own step. Covers own-file filters, commits
  per repo, linked worktrees, `packed-refs`, `--separate-git-dir`, index locks, ignores, rescan
  events, excludes, overlapping roots, the cap (Linux), explicit file watches, refused paths.
- `crates/kernel/src/invalidate.rs`:
  `host_edits_reload_two_clients_and_closing_one_preserves_the_other_watch`,
  `a_refused_watch_raises_one_warning`, activation, rescan folding, stale load rejection.
- `crates/kernel/src/workspace.rs`: `the_watcher_follows_the_current_repo_and_a_commit_anywhere`,
  `a_branch_made_outside_shows_in_the_branch_list`; `crates/app/tests/repos.rs` shows the warning.
- Run with `make check`.
