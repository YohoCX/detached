---
checked: 2026-12-25
covers:
  - crates/kernel/src/inbox.rs
  - crates/kernel/src/inbox
  - crates/app/src/sessions/team/messages.rs
---
# kernel::inbox

## Purpose
Messages between agent sessions ([decision](../../../decisions/2026-11-10-agent-messages.md)):
inboxes, groups, worker reports, watch results, wake with its cap, and a group's Stop. Receivers read
messages through `detached_read`'s `inbox` or `inboxPage`; the wake prompt `WAKE` carries none of it.

## Public API
- `Messages::get(cx)` is the local `View`; `Messages::in_scope(scope, cx)` a captured workspace's.
  `View` exposes `saved`, `group(id)`, `inbox(id)`, `watches()`, `fresh_name()`.
- `join(cx, id, Some(name) | None)` moves into a group (made if new) or out; an empty group goes.
- `new_group(cx, id)`, `set_wake(cx, id, on)`.
- `send(cx, from, &SendAct)` saves a message for another member of the sender's group.
- `report(cx, from, to, text)` saves a worker's final report (id `report:<worker>`) for its
  conductor; the same text again is a no-op, a different one an error.
- `watch(cx, watcher, &Identity, &WatchAct)`: one message once a running process is ready (or exits or
  fails first), or once a pipeline ends. `Watch { id, watcher, repo, target }` describes one.
- `workers(scope, cx)` lists the local worker sessions or the scope's mirrored ones. `Messages` wakes
  when a worker's `session::Summary` moves; its words wake its own session and the host's feed alone.
- `stop(cx, &session)` cancels the running turns of the session's group and holds its wakes.
- `WAKE`, `CAP` (5), `HELD` (the note of a refused wake), `DETACHED` (sender of watch results).

## Flow
1. Every edit goes through one writer task: it saves `messages.json` in the data directory, then
   publishes the view, posts a "Worker report received" notice for a report, and wakes the receiver.
   A failed save leaves the live state as it was.
2. At startup the writer loads the store, wakes conductors with an unread report and wake on, and
   reopens them even without a tab (`open_conductor`, via the chat index and the owning session).
   A worker dispatched but never reported gets an "interrupted" report saved for its conductor.
3. `Session::wake` defers while a session starts, runs a turn or waits for a quota reset; the
   strongest pending reason wins (report, then watch, then message).
4. `spend` checks the group's budget: messages count against `CAP`, watch results count outside Auto
   and Full, reports never do. A Stop refuses all. A refused wake notes `HELD`.
5. The woken turn keeps the owner's Auto or Full when the agent is in it, otherwise it runs in Ask.
   The backend must acknowledge the mode switch before `Item::Woken` and `WAKE`; after 10 s without
   it the session retries once, then leaves the message unread and the session idle; an unread report
   is tried again after 30 s (`WAKE_RETRY`) until it is read or the owner stops the turn.
   A woken turn that fails on a passing API error (`Cause::Transient`) gives its count back and is woken
   again after the session's retry delay; `retry_later` in [session](session.md).
   A wake whose conductor has no unread message left when it is about to start is skipped.
   A wake for a chat that ended on a trust change waits and says so; the owner's next message reopens it.
6. Once idle with no wake due, `unwake` restores the owner's mode and applies settings picked meanwhile.
7. `stop` marks the group's budget stopped and cancels or ends its members, and pauses
   the list they lead or work for. A user turn in any member (`user_turn`) clears the count and the hold.
8. `watch` turns wake on for the watcher. A process watch observes the `Proc` entity. A pipeline watch
   holds an `Interest` in `forge::pipelines`, refreshes it every 10 s and reads only fresh loads.
9. Without a pipeline id, the first fresh list fixes the lowest eligible id: the newest if running,
   else the one after. Three load failures in a row deliver the error, and an hour in which no
   pipeline came ends the watch with a word. Each watch fires once.
10. Each watch is in `Saved::watches` until its message is written. At startup `watch::restore` goes on
   with the pipelines; for a process, which ended with the app, it tells the watcher so. Its message
   opens a closed conversation, as a report does.
11. Remote: `capture` sends a scope its groups, the inboxes and wake of its conversations and
    groupmates, its watches and working workers; `project` installs that as the mirror. Later updates carry
    the inboxes and workers that changed, of a worker who only speaks its new words (`mirror::Patch`).

- The owner socket delegates shell sends to the same message store. The sender must be active
  in the authenticated terminal’s workspace and checkout. An optional generation checks the
  recipient’s runtime before the durable write and again before waking it.

## Gotchas
- Inboxes, groups and wake follow conversation IDs across tab closes and restarts; deleting a
  conversation (`forget`) clears its inbox, membership, wake, dispatch and watches. Counts are memory only.
- Groups span workspaces on one host; the budget key is the group name (or the id when ungrouped).
- A report follows its dispatch, not the group: moving the worker elsewhere still reaches the conductor.
- `inboxPage` (in `host/exec.rs`): up to 32 KiB and `limit` rows (default 50, 1–100). A cursor is
  `<byte>:<id>`; a partial cursor past the read bytes is refused. `all: true` replays read rows.
- A message is marked read only when its last byte was delivered; the plain `inbox` read marks all rows.
- In Auto or Full the woken turn's action cards are allowed at once (`Session::free` reads the live mode).

## Tests
- `crates/kernel/src/inbox/tests.rs` on `fake_claude`, Codex and Antigravity: reload, a report through a
  failed save, wake only with wake on, the sixth woken turn held, always-rules suspended, wake modes per
  provider, a transient failure's refund and rewake, a missing ack, Stop ending both sessions, process and pipeline watches, the interrupted worker.
- `crates/kernel/src/host/tests.rs`: `inbox_pages_mark_only_returned_text_and_keep_the_cursor_across_arrivals`,
  `oversized_inbox_report_reassembles_across_retries_and_reload`.
- `crates/app/tests/chat.rs` (`message_group_and_wake_survive_closing_and_reopening_a_chat`,
  `chats_in_one_group_message_each_other_and_a_message_wakes_the_one_with_wake_on`).
- Run: `cargo test -p detached-kernel inbox::`.
