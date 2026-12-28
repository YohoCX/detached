---
checked: 2026-12-25
covers:
  - crates/kernel/src/session/work.rs
  - crates/kernel/src/session/worker_asks.rs
---
# kernel::session::work

## Purpose

Run a brief from any chat of a named session in a fresh agent session on one of the session's
worktrees, and deliver the worker's final reply to that chat (the conductor). Also holds the
worker plumbing (`Live`, `policy`, `spec`, `report`) the task list reuses.

## Public API

- `work` host action: `repo` (absolute checkout), nonempty `brief`, optional `scope` and optional
  `agent` (`provider`, `model`, `effort`). Returns
  `worker` (conversation id), `repo` and, with a scope, the historical `estimate`.
- `answer` host action: `ask`, `allow` and an optional `reason`: a chat in Auto or Full answers a
  permission ask of its worker, once.
- The report reaches the conductor through `detached_read` as an inbox message with `report: true`.

## Flow

1. `start` needs an active turn of a session chat. `sessions::worker_checkout` resolves a usable,
   trusted worktree in the conductor's mission; with a scope, the run-record store gives an estimate.
   `room` counts the workers of missions and the participants of Councils that are at work in the whole app
   against the owner's "Up to N"; a full house refuses `work`.
2. The Council launch setting (`CouncilStart`) decides: Never refuses, Without asking goes on, Ask
   shows a card with checkout, brief, scope and estimate through `Session::ask_action` (allowed at
   once in the chat's Auto or Full mode, where the card stays as a record).
3. The worker opens with `agent`'s provider, model and effort; what it leaves out comes from the
   conductor, except that another provider starts on its own default model and effort. A provider
   off in Settings › Installed agents is refused. The mode is the conductor's Auto or Full when it runs in
   one, else asking mode; an agent without it takes the nearest stricter one (`Provider::works_in`).
4. `inbox::dispatch` saves worker, conductor, checkout and brief, groups the worker with the
   conductor (creating a group if needed) and turns the conductor's wake on, all before the brief.
5. The brief's turn carries the scope into its run record. When the worker settles,
   `inbox::save_report` saves `report` (final reply, error or why it stopped) and clears the
   dispatch in one write; then the worker ends.
6. An ask of the worker's CLI (`worker_asks::raise_ask`) goes to the conductor's inbox as
   `ask:<id>` and wakes it. It joins the owner's list after two minutes, or at once when the
   conductor is in another mode or cannot be woken. Questions and `ask_user` cards skip this.
7. On startup a dispatch with no report yields one interrupted report under the original worker id.

## Gotchas

- Policy and turn are rechecked after the card and
  before the brief. Worktree membership and branch trust are checked again at worker start.
- A worker that crashes in Auto or Full restarts on the same conversation (`Live::finish`).
- A provider that reopens the conductor or reuses an earlier worker conversation is refused.
- The worker's repo scope is its checkout; it can use group messages, permitted processes, checks
  and watches. Group Stop cancels the brief. The host keeps workers running across link drops.
- A failed report save keeps the worker and retries every minute; the first error goes to the
  conductor and Activity.
- A failed estimate lookup is reported and does not block dispatch. The estimate uses the turn's
  reported model while the model choice is unchanged, else the configured one; comparability is in
  [run records](../../../core/src/run_record.md).

## Tests

- `crates/core/src/host.rs`: `work_is_advertised_to_session_chats_and_requires_a_checkout_and_brief`.
- `crates/core/src/sessions/tests.rs`: `work_requires_an_active_member_with_a_trusted_branch`.
- `crates/kernel/src/session/tests.rs`: `a_worker_takes_the_conductor_s_mode_and_the_asked_provider_model_and_effort`,
  `a_worker_uses_its_worktree_and_group_and_keeps_its_final_report`,
  `auto_mode_starts_a_worker_from_any_session_chat_and_ask_mode_waits`.
- `crates/kernel/src/session/tests/resilience.rs`: `workers_run_at_once_without_a_limit`,
  `a_conductor_in_auto_answers_its_worker_and_the_owner_is_not_asked`,
  `a_worker_s_ask_goes_to_the_owner_when_the_conductor_is_silent_or_not_in_auto`.
- `crates/kernel/src/inbox/tests.rs`: `a_worker_report_survives_a_failed_write_and_wakes_off_the_cap`,
  `startup_reports_an_interrupted_worker_once`.
- `crates/app/tests/person/workers.rs`: a worker is started, watched, answered and read through the screen.
- Run: `make check`, or `cargo test -p detached-kernel worker`.
