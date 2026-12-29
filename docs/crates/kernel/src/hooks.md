---
checked: 2026-12-17
covers:
  - crates/kernel/src/hooks.rs
---
# kernel::hooks

## Purpose
Observes kernel state transitions in desktop and headless (`--host-service`) modes and spawns
matching enabled, consented `[[hooks]]` commands with typed JSON on `stdin`, routing optional
`notice` and `inbox` outputs and logging every run.

## Public API
- `init(cx)` (crate) — registers the `Hooks` global holding deduplication state.
- Event triggers (crate): `session_started`, `session_waiting`, `session_finished`,
  `finish_completed`, `mr_opened`, `mr_merged`, `observe_forge`, `observe_pipelines`,
  `issue_transitioned`, `branch_created`, `council_finished`.

## Flow
1. Kernel callers emit transitions (`session.started`, `session.waiting`, `session.finished`,
   `mr.opened`, `mr.merged`, `pipeline.failed`, `issue.transitioned`, `branch.created`,
   `council.finished`).
2. `observe_pipelines` edge-triggers `pipeline.failed` once per `(host, path, ref, pipeline_id)`
   and fetches up to 10 failed jobs with 4 KB UTF-8 log tails. `observe_mrs` primes on the first
   list fetch before emitting `mr.opened` / `mr.merged`.
3. `fire` finds matching active plugins (`Hook::matches` checks event and optional `branches`
   globs) on `blocking::run`, resolves cwd (repo > workspace first folder > `data_dir`), and runs
   `plugins::execute_hook` with the event JSON on `stdin` and a 30 s timeout.
4. Stdout matching `{"notice"?, "inbox"?}` (read by `plugins::parse_output`) notifies `Activity` (with
   optional `http(s)` Open action) and/or delivers to `inbox::deliver_plugin` (`from = "plugin:<id>"`,
   supporting `"current"` session resolution and the inbox wake cap). Non-JSON stdout and stderr
   tails are recorded via `plugins::log_hook_run` and `On::PluginLog` is invalidated.

## Gotchas
- Hook commands never interpolate untrusted text (titles, commit messages) into `argv`; all event
  data arrives on `stdin`.
- `[[secrets]]` are not yet injected into hook processes; hooks read tokens from the login env
  (see [BACKLOG.md](../../../BACKLOG.md)).
- `finish_completed` deduplicates by `FinishRecord.id` so a finished session fires once.

## Tests
- `crates/kernel/src/hooks.rs`:
  `pipeline_failure_fires_once_with_payload_routes_notice_and_inbox_and_logs`,
  `mr_filters_gate_opened_and_direct_merge_uses_seen_mr`,
  `plugin_log_invalidates_remote_feeds_and_other_workspaces`,
  `non_json_output_is_logged_and_plugin_inbox_respects_wake_cap`.
- Run: `cargo test -p detached-kernel hooks`.
