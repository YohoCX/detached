---
checked: 2026-12-07
covers:
  - crates/kernel/src/activity.rs
---
# kernel::activity

## Purpose
`Activity` is the global entity for what the app is doing and has said: running ops, notices
(`Notice`) and the log the Events app shows. A job is a core op that shows
and cancels here (docs/decisions/2026-12-07-kernel.md). Readers: `crates/app/src/notices.rs`,
`shell/jobs.rs`, `events.rs`; `kernel::invalidate` subscribes to `OpEnded`. Host ops and their
projection to clients: [kernel::remote](remote.md).

## Public API
- `Activity::global(cx)`: the one entity, made by `init` at kernel boot.
- `run_op(repo, label, f, cx)`: runs `f(core, op_id, progress)` on `blocking::stream` in the local
  scope; `Task<R>`. `cancel_op(id, cx)` sets core's cancel flag for that op.
- `ops`, `ops_in(scope)` (local ops of that scope plus a host's projected ones), `Op` (`line`, last
  8 `recent`, optional `tag`), event `OpEnded { scope, repo }`.
- `notify(n)` returns the notice id; `notify_with_details(n, details)` keeps `details` for Events.
- `dismiss(id)`, `remaining(id)`, `is_paused(id)`, `set_paused(id, paused)` for hover.
- `Notice`: `level`, `signal`, `title`, `body`, `repo` and conflicted `files`, `open`, `reveal`,
  `action` (a label and a `ToastAction`), `duration_ms`.
- `say(text, error)`: a notice of one line.
- `record(level, text)`, `log`, `unread`, `read_log()`.
- `background(text)`: a failure nobody waits for, a read warning without a notice.
- `config_problem(problem, cx)`: a warning toast for a JSON file moved aside or unreadable.

## Flow
1. `run_op` takes an id from `core.ops`, pushes an `Op` with its scope and notifies.
2. The job runs off the UI thread; its progress lines arrive batched per frame and set `line` and
   `recent` (`activity.rs:410`). The job calls `core.ops.finish(id)` when `f` returns.
3. When the task ends the op is removed and `OpEnded` is emitted; `invalidate` reloads that repo's
   status in that scope.
4. `notify` gives the notice the next id. Warn and Error go to the log as title, body and details
   on separate lines, details dropped when equal to the body.
5. Auto-dismiss: Info defaults to 6 s, Warn to none, `duration_ms` overrides; Error or a `Fail`
   signal never dismisses. A 250 ms tick counts down and skips paused ids (`activity.rs:253`).
6. `say(_, false)` takes the place of the last ordinary message, `say(_, true)` that of the same
   error, which stays until closed and is logged.
7. The log keeps 200 entries, dropping the oldest, and writes each to the log file ([core::logger](../../core/src/logger.md)),
   from which the next start reads them; an error or a warning is unread until `read_log`.
   A repeat of a kept row moves it to the end, raises its `count` and leaves it read if it was.

## Gotchas
- `run_op` always uses the local scope; a call for another scope goes through `run_op_in` or
  `run_tagged` (crate-private).
- Cancel is cooperative: `f` must run under `core.op(id, …)` and watch its flag.
- An Info notice is logged only where it can be acted on; one that brings a chat or a mission back is not, since its
  title may be the words of a prompt.
- `config_problem` does nothing before `init`.
- Timers run on the background clock: tests drive them with `advance_clock`.

## Tests
- `crates/kernel/src/activity.rs`: `an_op_is_recorded_while_it_runs_and_removed_when_it_ends`,
  `a_cancel_reaches_the_running_op_and_it_stops`, `info_notices_go_after_6_s_and_others_stay`,
  `a_report_keeps_diagnostics_in_one_event_and_shows_the_summary`,
  `toast_hover_pauses_auto_dismiss_and_failures_stay`, `the_log_keeps_200_and_drops_the_oldest`,
  `unread_counts_and_clears`.
- Run: `cargo test -p detached-kernel activity::`.
