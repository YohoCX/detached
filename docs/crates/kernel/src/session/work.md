---
covers:
  - crates/kernel/src/session/work.rs
---
# kernel::session::work

## Purpose

Run a mission conductor's brief in a fresh agent session on one of the mission's worktrees
and deliver the worker's report to that conductor.

## Public API

- `detached_act` action `work` takes `repo` (the absolute checkout path) and `brief`
  (nonempty instructions). It returns `worker` (the conversation ID) and `repo` on dispatch
  (`crates/kernel/src/session/work.rs:19`).
- `detached_read` returns the final reply or a failure summary as an inbox message
  with `report: true`.

## Flow

1. The host resolves a usable, trusted worktree in the conductor's mission. The Council launch
   setting controls dispatch. In Ask, the conductor's chat shows the checkout and full brief.
   Without asking proceeds after validation. Never refuses the call.
2. The worker opens with the conductor's provider and model choices in asking mode.
   The host saves group membership before sending the brief. A new group is created when
   the conductor has none.
3. The worker uses a normal agent turn with snapshots, permissions and usage records. After
   the turn, the host saves the report to the conductor's inbox before the notice and closes
   the worker. Report wake follows the conductor's existing preference.

## Gotchas

- The host rechecks the conductor's turn and launch setting before dispatch and validates
  worktree membership and branch trust at worker startup and when the turn begins.
- The worker's host repo scope is its checkout. It can use group messages, permitted processes,
  checks and watches. Group Stop cancels the brief.
- Opening a worker's question through Needs you shows its live chat in the owning session.
- If the inbox save fails, the host reports the error. The provider transcript holds the reply.

## Tests

- `crates/core/src/host.rs` tests discovery and the action's arguments.
- `crates/core/src/sessions/tests.rs` tests membership and branch trust.
- `crates/kernel/src/session/tests.rs` covers Never and Without asking, worktree scope,
  permission handling, group Stop and the saved report.
- `crates/app/tests/chat.rs` covers approval, decline, opening a worker question and reading
  the report.
