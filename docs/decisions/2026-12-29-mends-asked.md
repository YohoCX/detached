# Stop repeating git, plugin, log, and remote work

2026-12-29. Several hot paths repeated work the app had already done or did not need yet: listing worktrees,
checking overlaps, walking repositories, scanning disabled plugins, re-reading status after arming watches,
resending full remote process logs, and re-capturing unchanged remote state during chat streaming.

## Worktree candidates without scanning every repository

Opening "Add a repository" listed worktrees for every repository in the workspace and ran `git status` in each
one, including worktrees already refused because another mission owned them. The offer to reuse an existing
worktree arrived only after that whole pass finished.

- `candidates_in` discovers main repositories with `AppState::main_repos_of` instead of `repos_of`, skips
  `git status` for refused rows, and exposes `repo_candidates` without change counts for one picked repository.
- Over the wire, `WorksetQuery::RepoCandidates` is used at level 2 and up; older hosts receive `Candidates`.
- Rejected: splitting the "Adopt existing worktrees" sheet into two passes that fill counts after rows appear.
  Keeping it single-pass stays simpler now that refused trees skip `git status` and `main_repos_of` removes the
  extra worktree pass.
- Rule: `core::sessions::candidates::candidates_in`, `kernel::calls::Scope::worktree_candidates`.
- Tests: `core::sessions::tests::candidates_skips_status_for_refused_worktrees`,
  `person::budgets::adding_a_repository_checks_only_the_picked_repo_without_git_status`.

To look at: the adopt-worktrees sheet still runs `git status` on non-refused trees before showing rows; with
many unowned worktrees, counts may still want a second pass. Also check whether `main_repos_of` can ever miss a
main checkout that `repos_of` would have included.

## Reuse cached status and walk the file tree once

Refreshing changed files or the file tree ran `git status` right after `On::Status` had already read it, and
building the file tree walked the repository directory twice.

- `calls::files::compare` and `calls::files::tree` accept cached `RepoStatus` changes from the local workspace
  when present, falling back to `git status` when absent.
- `git::files::tree_with_changes` builds the tree in one `fs::read_dir` walk using `ignore::gitignore::Gitignore`.
- Rejected: changing `git::snapshot::may_need_prune` to count packed turn refs against `KEEP`, because existing
  test `may_need_prune_handles_non_utf8_packed_refs` asserts it returns `true` for a single packed turn ref.
  Batch deletion with `git update-ref --stdin` was already in place.
- Rule: `core::git::files::tree_with_changes`, `kernel::calls::files::compare`, `kernel::calls::files::tree`.
- Tests: `kernel::calls::files::tests::compare_and_tree_reuse_cached_repo_status_without_git_status`,
  `core::git::files::tests`.

To look at: decide whether `may_need_prune` and `may_need_prune_handles_non_utf8_packed_refs` should change so
packed refs stop running `git for-each-ref` on every turn after `git gc`. Also check whether `tree_with_changes`
matches `ignore::WalkBuilder` on nested `.gitignore` files and global git ignore rules.

## Avoid doubling status loads when watches arm

At startup and when switching missions, both workspace sync and `watching::follow` started `git status` for
every repository, discarding the first in-flight result or firing `On::Status` twice.

- `invalidate` records a monotonic sequence whenever a repo's `status_in` starts. `watching::follow` notes the
  sequence before calling `watcher.set_all` and skips its post-arm `status_in` for repos whose load started
  after that point.
- Rejected: waiting for `watcher.set_all` to finish before starting startup and mission-switch status loads,
  which would delay showing repository state behind OS watch registration.
- Rule: `kernel::invalidate::watching::follow`, `kernel::invalidate::status_started_since`.
- Test: `kernel::invalidate::tests::startup_and_mission_switch_read_each_repos_status_once_with_watcher`.

To look at: an external edit that happens between an in-flight `status_in` reading disk and `watcher.set_all`
finishing could now be missed until the next file event, whereas a second post-arm read would have caught it.

## Incremental process logs across machines

Watching a chatty process on another machine fetched the whole log tail (up to 4 MiB) on every batch of new
lines, keeping the link busy and slowing other requests to that machine.

- `ProcessLog` sends an optional `since_revision` at wire level 2+. The host replies with only lines appended
  since that revision, or a reset with the full tail if the ring wrapped or the process restarted.
- Clients accept both `LogReply::Delta` and the older plain `Vec<String>` via an untagged enum, resetting their
  cursor when the host's `boot` changes.
- Rejected: streaming process logs over the workspace projection feed, which would push log traffic even when
  nobody views the log and require new projection frames.
- Rule: `kernel::proc::log::log_in`, `kernel::proc::log_since`.
- Test: `kernel::proc::tests::remote_process_log_fetches_only_new_lines_and_recovers_on_overflow_and_restart`.

To look at: check wire level 2 negotiation with older hosts and clients for both `ProcessLog` and
`RepoCandidates`, and check cursor reset if a process restarts under the same name between two polls.

## Keep chat streaming separate from the rest of remote projection

While an agent streamed output in a remote workspace, the host re-captured and diffed every subsystem up to 60
times a second, and the client eagerly fetched council history for every repository in the remote workspace.

- Non-chat projection fields sit inside `Arc<Rest>` (`#[serde(flatten)]`). Only non-chat observers mark `other`
  dirty; pure chat chunks reuse `last.rest` and skip non-chat diffs via `Arc::ptr_eq`.
- `Shell::sync_watchers` no longer prefetches remote council rounds; they load when Councils is shown.
- Rejected: per-subsystem dirty flags for all twelve subsystems (extra state and risk of missed observers), and
  a 100 ms throttle on non-chat capture (delays interactive non-chat updates when `other` already skips them
  during pure chat streaming).
- Rule: `kernel::remote::projection::Snapshot::capture`, `kernel::remote::host::observe`,
  `app::shell::view::Shell::sync_watchers`.
- Tests: `kernel::remote::tests::streaming_chat_chunks_do_not_recapture_unchanged_subsystems`,
  `person::budgets::connecting_to_another_machine_does_not_fetch_council_history_until_shown`.

To look at: verify every field in `Rest` has an observer in `remote::host::observe` that sets `other` so no
silent update waits for another subsystem to change, and verify `#[serde(flatten)]` keeps exact wire parity.

## Skip duplicate turn-end refs and status refreshes for unchanged repos

At the end of an agent turn, every repository in the mission wrote a second snapshot ref, checked turn-ref
pruning, and triggered `invalidate::status_in` even when no working-tree files changed, re-running `git status`,
acceptance previews, and overlap checks across untouched repositories.

- `git::snapshot::snapshot_after` skips locking, `git update-ref`, and pruning when the computed end tree matches
  the turn-start tree already pinned at turn start. `Session::apply_turn_changes` calls `invalidate::status_in`
  only when `end != start` (diffing and `Docs::read` were already gated on changes).
- Rejected: skipping the turn-end tree check based on tool names (misses bash, hooks, and external edits), and
  combining `list_changes` with `compare_line_counts` into one `--raw --numstat` diff (the two use different
  `--ignore-submodules=all` and `--diff-algorithm=histogram` flags and run only when files changed).
- Rule: `core::git::snapshot::snapshot_after`, `kernel::session::events::turn_changes`,
  `kernel::session::events::Session::apply_turn_changes`.
- Tests: `kernel::session::tests::an_unchanged_turn_skips_duplicate_refs_and_status_refreshes`,
  `person::budgets::a_read_only_turn_does_not_recheck_unchanged_repos`.

To look at: a turn that only stages, commits, or switches branches without changing working-tree files now relies
on the file watcher to refresh repository status (same as edits made outside a turn).

## Small ones

- Overlap checks short-circuit before reading worksets or running git when no peer mission shares a repository
  (`kernel::workset::overlaps`, `core::sessions::overlap::overlaps`; disjoint-path filtering was already there).
- Hook dispatch and schedule collection check `plugins::has_enabled` and dev plugins before spawning or scanning
  plugin directories, skipping hashing for disabled scopes (`kernel::hooks`, `kernel::plugins::collect_schedules`).
