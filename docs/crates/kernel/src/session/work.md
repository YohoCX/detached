---
covers:
  - crates/kernel/src/session/work.rs
---
# kernel::session::work

## Purpose

Run a brief from any chat of a named session in a fresh agent session on one of the session's
worktrees and deliver the worker's report to that chat (the conductor).

## Public API

- `detached_act` action `work` takes `repo` (the absolute checkout path), `brief`
  (nonempty instructions) and optional `scope` (work item, file, repo and owner decision counts
  and whether the brief fits one context). It returns `worker` (the conversation ID), `repo`
  and, with scope, the historical `estimate` on dispatch.
- `detached_read` returns the final reply or a failure summary as an inbox message
  with `report: true`.

## Flow

1. The host resolves a usable, trusted worktree in the conductor's mission. The Council launch
   setting controls dispatch. In Ask, the conductor's chat shows the checkout, full brief,
   supplied scope and comparable history; in the chat's Auto or Full mode that card is allowed at
   once and stays as a record (`Session::ask_action`). Without asking proceeds after validation.
   Never refuses the call.
2. The worker opens with the conductor's provider, model and effort, in its Auto or Full mode
   when the conductor runs in one, else in asking mode.
   The host saves the worker ID, conductor ID, checkout, brief and group membership together before sending the brief. A new group is created when
   the conductor has none.
3. The brief's turn saves the agreed scope with its run record. After the turn, the host saves the
   report to the conductor's inbox before the notice and closes the worker. Dispatch turns on
   the conductor's wake, so the report wakes it. Saving the report clears its dispatch in the same write.
   On startup a pending dispatch produces an interrupted report from the original worker ID.
4. The host keeps the worker running across link drops. It publishes group membership,
   worker activity and saved reports to the conductor's scoped message view.

## Gotchas

- The host rechecks the conductor's turn and launch setting before dispatch and validates
  worktree membership and branch trust at worker startup and when the turn begins.
- A plan loop reserves its stage worktree until the loop stops or completes.
- The worker's host repo scope is its checkout. It can use group messages, permitted processes,
  checks and watches. Group Stop cancels the brief.
- Opening a worker's question through Needs you shows its live chat in the owning session.
- If the inbox save fails, the host keeps the worker and retries the same report every minute.
  The live conductor and Activity show the first error.
- If the estimate lookup fails, the host reports the error and the worker can still dispatch.
  The estimate uses the conductor's reported model while its selection matches the start of the
  turn. Otherwise it uses the configured model. Comparability rules are in [run records](../../../core/src/run_record.md).

## Tests

- `crates/core/src/host.rs` tests discovery and the action's arguments.
- `crates/core/src/sessions/tests.rs` tests membership and branch trust.
- `crates/kernel/src/session/tests.rs` covers Never and Without asking, worktree scope,
  dispatch from a non-conductor chat in Auto mode without a waiting card and in Ask mode with one,
  permission handling, group Stop, the saved report and reuse of the scoped turn record.
- `crates/app/tests/chat.rs` covers approval, decline, opening a worker question and reading
  the report. It also checks scope and historical estimates on the approval card.
