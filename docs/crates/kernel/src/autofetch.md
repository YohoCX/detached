---
checked: 2026-12-07
covers:
  - crates/kernel/src/autofetch.rs
  - crates/core/src/git/pull.rs
  - crates/app/src/repos/pages.rs
---
# Automatic fetch

## Purpose

The kernel fetches the local workspace's repositories in the background on an interval set in Git
Settings. The repository row shows auto-fetch errors.

## Public API

- `autofetch::set_manual_batch(running, cx)` — marks a manual bulk fetch or pull so ticks skip.
- `pull::auto_fetch_seconds(settings)` — `git.autoFetchSeconds`, default 300; zero disables.
- `pull::set_auto_fetch_seconds(state, seconds)` — saves it (`SettingsEdit::AutoFetchSeconds`).
- `api::auto_fetch(state, repo, op_id)` — `Ok(false)` when it skipped a busy repo.

## Flow

1. Git Settings saves the interval on the selected machine. The kernel observes `Settings` and
   restarts its timer when the interval changes.
2. A tick skips while a workspace switch is pending, a manual batch or a `Fetch`/`Pull` Activity
   op runs, or the previous round is still going.
3. A round fetches up to four repos at a time, one per Git common directory (linked worktrees
   share it), with `git fetch --all --no-write-fetch-head --no-recurse-submodules`. Each repo
   rechecks the skip conditions.
4. A fetch that ran sets or clears `Repo::auto_fetch_error`, and `invalidate::fetched` refreshes
   status and sends `On::Fetched` for every checkout of that family, locally and to mirror clients.

## Gotchas

- Only the local workspace is fetched; a host fetches its own on its own timer.
- The timer runs without a window and shows no status message, progress row or toast.
- Auto-fetch only try-locks the checkout lock and the common Git dir lock; a busy lock skips the
  repo and leaves the checkout and `FETCH_HEAD` untouched.

## Tests

- `crates/core/src/git/pull.rs`: `auto_fetch_settings_default_to_300_and_keep_other_git_settings`,
  `auto_fetch_skips_a_busy_worktree_and_leaves_head_and_fetch_head_alone`.
- `crates/kernel/src/autofetch.rs`: `a_busy_tick_skips_and_auto_fetch_updates_the_current_workspace_quietly`,
  `an_enabled_interval_reports_a_repo_error_and_success_clears_it` (GPUI clock).
- `crates/kernel/src/forge.rs`: `forge_reads_match_on_loopback_and_fetch_refreshes_the_branch_mr`.
- `crates/app/tests/repos.rs`: `git_settings_turn_auto_fetch_off`.
- Run: `cargo test -p detached-kernel autofetch`, `cargo test -p detached-core pull`.
