---
checked: 2026-12-07
covers:
  - crates/core/src/git/mod.rs
  - crates/core/src/git/runner.rs
  - crates/core/src/git/cred_tests.rs
  - crates/core/src/git/status.rs
  - crates/core/src/git/branches.rs
  - crates/core/src/git/checkout.rs
  - crates/core/src/git/pull.rs
  - crates/core/src/git/remotes.rs
  - crates/core/src/git/log.rs
  - crates/core/src/git/graph.rs
  - crates/core/src/git/diff.rs
  - crates/core/src/git/files.rs
  - crates/core/src/git/snapshot.rs
  - crates/core/src/git/discovery.rs
  - crates/core/src/git/testutil.rs
---
# core::git

## Purpose
Every git process core starts goes through `runner`; the modules on top read status, branches,
history, diffs and files, and make the repo writes CLAUDE.md allows (switch, stash, fetch, pull,
prune, branches, turn snapshots and restores). Callers: `core::api` (each long
op runs in `s.op(op_id, …)` for its `Cancel`), sessions, Council, forge and the task list; the
kernel reaches them only through `kernel::blocking`. Managed worktrees: [git/worktree.md](git/worktree.md);
auto-fetch: [autofetch.md](../../kernel/src/autofetch.md); `patch::file_patch`:
[notes.md](../../app/src/sessions/changes/notes.md). Refs and files under the git dir:
[write-git-dir-store](../../../decisions/2026-11-12-write-git-dir-store.md).

## Public API
- `runner::run(env, repo, args, Kind, Opts)` / `out`: the one spawn point. `Kind::{Read, Network,
  Write}`; `Opts`: `cred`, `cancel`, `progress`, `silence`, `lines`, `tick`, `read_limit`, `index`, `input`.
- `Output::ok()` turns a non-zero exit into `Error::Git { code, stderr }`; `error_summary(stderr)`
  is the one line the app shows, paths and URLs shortened.
- `git::arg` refuses an empty or `-`-leading name; `locked(state, repo, f)` runs `f` under the
  checkout's lock; `ALLOW_PROTOCOL` is the key agent and process spawns set empty.
- `status::status` → `RepoStatus` (porcelain v2, last commit, in-progress op from git-dir files);
  `commits` and `parse_commit` read the `%H %s %an %ct` summary format.
- `branches::{list, create, set_upstream, delete, delete_remote, prune}`; `delete` without force
  answers `NotMerged { commits }` instead of an error.
- `checkout::checkout(target)`: `Local`, `Remote` (`--track`), `Rev` (`--detach`) → `Switched`,
  `Carried`, `Refused` or `StashKept`.
- `pull::{fetch, pull}`, crate `pull_with_status` (confirmed pull) and `auto_fetch`;
  `auto_fetch_seconds`/`auto_fetch_period` read the `git` settings block.
- `remotes::{remotes, cred, lfs_cred, lfs_in_play, network}`; `fetch_mr` (moves only
  `FETCH_HEAD`) and `fetch_refs` (moves only the refspecs' destinations).
- `log::log` streams `LogEvent`s for a `LogQuery`; `commit_details`, `branches_containing`,
  `merge_base`, `range_log`, `hunk_ranges`. `graph::Graph::place` lays out one row's lanes.
- `diff::{list_changes, file_diff, content, compare_base, working_line_counts}`; images
  (`image`, `image_bytes`, `loose_image`), files outside a repo (`loose`).
- `diff::{save_text, write_text, format_text, text_version}`: a tab's save, checked or not.
- `files::{paths, list_files, tree, children, walker, working_file, revision_file}`; hidden
  names (`TreeSettings`, `hide`, `change_hidden`) live in the `files` settings block.
- `discovery::discover(folders, excluded)`: repos up to three levels below each folder; the worktrees of an
  excluded one are left out with it.
- `snapshot::{snapshot, plan, apply}` with `Restore`, `Change`, `Skip`; crate `back_up_dirty`.
- `testutil::Sandbox` (tests and the `testutil` feature): temp HOME, global config, no system
  config, `GIT_ALLOW_PROTOCOL=file:http:ssh`; `clone_pair`, `commit`, `hook`.

## Flow
1. A write takes `git::locked` (keyed on the canonical path). Fetch and pull's fetch hold only the
   canonical common git dir's lock (`sync_lock`), so linked worktrees never fetch at once and a
   slow remote never blocks the checkout; pull takes `locked` after the fetch, for the merge.
2. A network call gets `remotes::cred`: per https remote host with an account, `-c
   credential.https://<host>.helper=` and an inline helper reading `WB_USER_<n>`/`WB_TOKEN_<n>`
   from the env (`accounts/mod.rs:143`).
3. `runner::run` drops inherited `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, adds the login env,
   cred args and `-C repo`, sets `PATH`, `GIT_TERMINAL_PROMPT=0`, `LC_ALL=C`; Read adds
   `GIT_OPTIONAL_LOCKS=0`; Network puts `--progress` after `fetch`/`push`. Own process group.
4. Two threads read stdout and stderr to EOF; every 50 ms the loop hands stderr lines (split on
   `\r` and `\n`) to `progress` and stdout lines to `lines`, whose `false` kills the group.
5. Limits: Read 30 s (or `read_limit`), Network 120 s of stderr silence; both stop on cancel. Write 300 s.
6. A stopped Network call gets SIGTERM to its group, SIGKILL after 5 s, so git removes its lock
   files (`runner.rs:233`); a stopped Read gets SIGKILL.
7. Once git exits the loop reads at most `DRAIN` (1 s) more and returns; a hook's background job
   keeps the pipes, and the reader threads keep draining them.
8. Checkout: `switch`; a non-zero exit with HEAD on the target (a failing post-checkout hook) is
   `Switched` with a warning (`checkout.rs:50`). Only "would be overwritten" goes on.
9. It runs `stash push --include-untracked -m "detached: <from> -> <to> <time>"`, switches again,
   `stash apply --index` (plain apply on "conflicts in index"), and drops the stash by its SHA.
   A failed apply keeps it (`StashKept`), on the original branch if the second switch failed.
10. Pull: verify the expected status (confirmed pull), fetch the upstream remote, count
    `HEAD...@{u}`; only when behind and not ahead: verify again, check cancel, `merge --ff-only`.
11. Snapshot: a copy of the index in the git dir, `add -A`, `write-tree`, then
    `refs/detached/turns/<millis>-<tree>` points at that tree; the newest 200 stay.
12. Restore: `plan` takes an `undo` snapshot and compares the `to`, `end` and current trees;
    `apply` does nothing (None) when the worktree tree is no longer `undo`.
13. Otherwise `apply` deletes the removed paths, as a folder may stand where a file was, checks out
    the written ones from `to` through a temp index, 500 per `checkout-index -f`, and returns the new tree.

## Gotchas
- On Unix a write requests graceful shutdown after five minutes or on cancellation. The checkout
  lock remains held until the writer and its known descendants exit. A stopped write reports an
  uncertain outcome and is not retried. Windows has no way to ask, so 5 s later the write is ended by
  force, which may leave `index.lock`; the message says so.
- Read's 30 s covers `cat-file --filters`, which may download LFS objects for a diff side or image;
  streamed `log` sets no time cap (it cancels) and flushes batches every 200 ms and on errors.
- A `lines` callback that stops git yields `Output { code: 0 }` with empty stdout, not an error.
- `locked` keys on the path as passed, not canonicalized; the sync lock is canonical.
- Hooks inherit git's env, so the token goes only to Network calls, and to switch, merge and
  `cat-file --filters` when `lfs_in_play` (`info/attributes`, or a `.gitattributes` naming
  `filter=lfs` at HEAD or the target). ssh remotes get no token.
- `LC_ALL=C` is load-bearing: branches and checkout match English stderr ("not fully merged",
  "would be overwritten", "conflicts in index").
- Names from the user go through `arg`; `diff` passes file paths to `ls-files` as `:(literal)`.
- Snapshot refs point at trees, not commits, so `log --all` and the graph never show them. A crash
  can leave a `detached-<pid>-<nanos>.index` in the git dir.
- A restore skips submodules, files ignored now, files the turn created and the user edited, and what
  would come back over a skipped one.
- Diff sides cap at 5 MB; a NUL in the first 8 KB is binary. Worktree reads refuse paths through
  a symlinked folder or a nested checkout (`files::working_path`).
- `default_base` tries `origin/HEAD`, then `dev`, `main`, `master` on origin, then local.
- `save_text` serializes saves process-wide; a checked save compares the disk text's SHA-256 with
  the base and keeps CRLF and the final newline; mixed endings and an emptied text stay as given.
- `log`: 7 to 40 hex characters filter by hash prefix before the 100 000-row cap; text, author or
  single-file (`--follow`) filters drop the graph.
- Discovery stops at a `.git`, skips dot folders and `node_modules`; the first folder wins a repo.
- `branches::delete_remote` is `git push <remote> --delete <name>` with a lease on what the last fetch saw;
  without `force` it names the commits that only that branch holds.

## Tests
- `runner.rs`: `cancel_stops_the_whole_group_and_leaves_no_lock`,
  `silent_server_is_stopped_after_the_silence_limit`, `network_calls_stream_progress_lines`.
- `cred_tests.rs`: `hooks_get_no_token_without_lfs`, `switching_to_a_commit_that_adds_lfs_gets_the_token`,
  `a_fast_forward_that_first_adds_lfs_gets_the_token`.
- `checkout.rs`: `stashes_switches_and_reapplies`, `keeps_the_stash_when_it_conflicts_on_the_target`,
  `failing_post_checkout_hook_still_counts_as_switched`, `hook_background_job_does_not_hold_the_result_or_the_lock`.
- `pull.rs`: `a_confirmed_pull_leaves_both_branches_unchanged_if_checkout_moves_during_fetch`,
  `diverged_is_reported_and_left_untouched_despite_a_post_merge_hook`.
- `branches.rs`: `delete_lists_commits_not_in_upstream_or_head`, `names_that_git_would_read_as_options_are_rejected`.
- `remotes.rs`: `mr_fetch_goes_to_the_given_remote_and_moves_no_ref`, `lfs_is_in_play_from_head_target_or_info_attributes`.
- `snapshot.rs`: `restore_undoes_a_bash_edit_and_removes_what_the_turn_created`,
  `a_plan_the_worktree_moved_on_from_applies_nothing`, `recovery_backs_up_staged_and_working_contents_before_cleaning`.
- `diff.rs`: `repo_reads_keep_symlinks_at_the_checkout_boundary_and_skip_special_files`,
  `a_checked_save_keeps_a_changed_or_deleted_file_and_accepts_an_already_written_edit`.
- `log.rs`: `a_hundred_thousand_commits_stream_with_lanes_and_the_cap_stops_git`; `graph.rs`:
  `criss_cross`, `octopus`; `status.rs`, `files.rs`, `discovery.rs` and `mod.rs` test next to the code.
- Run: `cargo test -p detached-core git::`.
