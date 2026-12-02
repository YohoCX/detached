---
covers:
  - crates/kernel/src/autofetch.rs
  - crates/core/src/git/pull.rs
  - crates/app/src/repos/pages.rs
---
# Automatic fetch

## Purpose

The kernel fetches the selected local workspace's repositories in the background. Git Settings
controls the interval, and the repository row shows fetch errors.

## Public API

- `autofetch::set_manual_batch(running, cx)` marks the lifetime of a manual bulk fetch or pull.
- `pull::auto_fetch_seconds(settings)` reads `git.autoFetchSeconds`, with a default of 300.
- `pull::set_auto_fetch_seconds(state, seconds)` saves the interval. Zero disables the timer.
- `api::auto_fetch(state, repo, op_id)` returns whether it ran, or an error from Git.

## Flow

1. Git Settings saves the interval on the selected machine through `Scope::edit_settings` with
   `SettingsEdit::AutoFetchSeconds`. The kernel restarts the timer when the interval changes. A tick skips while a manual fetch,
   pull or automatic round is in progress (`crates/kernel/src/autofetch.rs:68`).
2. The round takes up to four repositories at a time from the local backing workspace, sharing one
   fetch across linked worktrees. Git fetches all remotes with the configured credentials.
3. The completion refreshes the captured workspace's affected checkouts, reloads held branch MR
   resources and publishes `On::Fetched` to named resources in that scope and to interested
   mirror clients. Failures appear on the repo row and a later successful fetch clears them.

## Gotchas

- The timer runs without a window and creates no status message, progress row or toast.
- The common Git directory lock covers fetch and pull across linked worktrees. Auto-fetch skips
  a busy lock and leaves both the checkout and `FETCH_HEAD` as they were.

## Tests

- `crates/core/src/git/pull.rs` covers the default, settings persistence, the shared lock and Git refs.
- `crates/kernel/src/autofetch.rs` uses GPUI's clock to cover skipped ticks, workspace scope, disabling
  and enabling, repo-local errors and the refresh of a held scoped resource.
- `crates/kernel/src/forge.rs` covers reloading the branch MR on fetch completion.
- `crates/app/tests/repos.rs` covers turning auto-fetch off from Git Settings.
