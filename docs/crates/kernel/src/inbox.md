---
covers:
  - crates/kernel/src/inbox.rs
  - crates/kernel/src/inbox
---
# kernel::inbox

## Purpose
Messages between agent sessions (PLAN-AGENT-HOST §9): each session's `Inbox`, the owner's groups,
wake with its cap, a group's Stop, and `watch`. A message is data the receiver reads through
`detached_read`'s `inbox`; the wake prompt, `WAKE`, carries none of it. The host's tools call
`send` and `watch` (`crates/kernel/src/session.rs`, `host_tools`); the chat's group menu calls
`join` and `set_wake`, its Stop calls `stop`.

## Public API
- `Messages` — the global entity: `inboxes` by session id, `groups`, `wake` (ids with wake on);
  `Messages::get(cx)`, `group(id)`, `inbox(id)`, `fresh_name()`.
- `Message { id, from, text, reply_to, read }` — `from` is a session id or `DETACHED`.
- `join(cx, id, Some(name) | None)` — into a group, made if new, or out; an empty group goes.
- `set_wake(cx, id, on)`.
- `send(cx, from, &SendAct)` — refused unless `to` is another member of `from`'s group.
- `watch(cx, watcher, &WatchAct) -> Result<String>` — one message once a running process is ready
  (or exits or fails first), or once a pipeline ends.
- `stop(cx, &session)` — cancels the running turns of the session's group and holds its wakes.
- `WAKE`, `CAP` (5), `HELD` (the note of a wake refused), `DETACHED`.

## Flow
1. `deliver` appends to the receiver's inbox and, with its wake on, calls `Session::wake` on its
   open session.
2. `Session::wake`: busy or starting, it sets `wake_due` and is woken when its turn ends; idle,
   `spend` counts the turn against the group's cap (a lone session counts alone). The backend
   must acknowledge the switch to asking mode before the session records `Item::Woken` and
   sends `WAKE` (`crates/kernel/src/session.rs:765`).
3. While a wake is pending or running, the session suspends always-rules and holds settings.
   A refusal aborts the wake. If the acknowledgement is missing after 10 seconds, the session
   closes and returns queued prompts. A later mode change away from asking cancels the woken
   turn. Once idle with no wake due, `unwake` restores the owner's mode and applies held settings.
4. A user's prompt in any member (`user_turn`) clears the group's count; `stop` sets it to `CAP`.
5. `watch` observes the `Proc` entity, or holds an `Interest` in `forge::pipelines(repo)`, reloads
   it every 10 s and reads only loads made after the watch: the first fresh list fixes the lowest
   id that counts (its newest if that runs, else the next). The first answer delivers once and
   drops the watch.

## Gotchas
- Inboxes, groups and wake are kept by conversation id and live for the run, not across restarts;
  `Chat::end` takes its sessions out of their group and turns wake off.
- Waking requires the provider to support an in-session switch to asking mode.

## Tests
- `crates/kernel/src/inbox/tests.rs` on `fake_claude` (`fake-wake:`, `reply`, `bash`): a message is
  a tool result and never prompt text; wake only with wake on, and after a busy turn; the sixth
  woken turn held until a user turn; always-rules suspended; `auto` asked in and back after; a
  frame in another mode stops the turn; two sessions finish one change and one Stop ends both; a
  process's readiness and a pipeline's end each give one message.
- The Codex receiver test covers a confirmed read-only wake, mode restoration, and a missing
  acknowledgement that closes the session and returns the queued prompt.
- `crates/app/tests/chat.rs` checks that the wake appears and reads the inbox after the delayed
  acknowledgement.
- Run: `cargo test -p detached-kernel inbox::`.
