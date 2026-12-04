---
covers:
  - crates/kernel/src/inbox.rs
  - crates/kernel/src/inbox
  - crates/app/src/sessions/overview/room.rs
---
# kernel::inbox

## Purpose
Messages between agent sessions (PLAN-AGENT-HOST §9), including worker reports and watch results.
Receivers read messages through `detached_read`'s `inbox` or `inboxPage`. A wake sends the fixed prompt `WAKE`.

## Public API
- `Messages::get(cx)` reads the local view. `Messages::in_scope(scope, cx)` reads the view for
  a captured workspace. The view exposes `saved`, `group(id)`, `inbox(id)`, `watches()` and
  `fresh_name()`.
- `Watch { id, watcher, repo, target }`: what a live process or pipeline watch is about.
- `Message.from` identifies the sender by conversation ID or `DETACHED`.
- `inboxPage(after, limit, all)` returns up to 32 KiB of UTF-8 text and at most `limit` rows
  (default 50, range 1–100). Each row's `cursor` resumes after its text, even within one report.
  Append parts with the same ID until `complete` is true. An empty page ends the scan.
- `join(cx, id, Some(name) | None)` — into a group, made if new, or out; an empty group goes.
- `new_group(cx, id)` creates a group with the first available name and puts `id` in it.
- `set_wake(cx, id, on)`.
- `send(cx, from, &SendAct) -> Task<Result<String>>` saves a message for another member of the sender's group.
- `join_worker(cx, conductor, worker)` saves both IDs in the conductor's existing group or creates one.
- `report(cx, from, to, text) -> Task<Result<()>>` saves a worker's final report for its assigned conductor.
  It follows that assignment across group changes. Repeating the same report is idempotent.
- `watch(cx, watcher, &Identity, &WatchAct) -> Result<String>` — one message once a running process is ready
  (or exits or fails first), or once a pipeline ends.
- `workers(scope, cx)` lists the local worker sessions or the scope's mirrored workers.
- `stop(cx, &session)` — cancels the running turns of the session's group and holds its wakes.
- `WAKE`, `CAP` (5), `HELD` (the note of a wake refused), `DETACHED`.

## Flow
1. `deliver` queues an inbox append. The writer saves to `messages.json` in the data directory before
   publishing the updated inbox, posting a report notice, or waking the receiver. A hibernated, crashed or failed chat resumes on a new wake. A pending crash backoff still applies.
   After host startup, an enabled unread report reopens its conductor even without a tab. Recovery
   uses the indexed provider, session, tab and settings. For an older conversation it looks up
   the visible mission by scratch folder or uniquely owned checkout.
   A cold open uses Ask when the previous mode is unavailable. A failed save leaves the live state
   intact. The read tool saves progress before returning. A paged read advances only for selected
   text and marks a message read when its last byte is delivered. The original `inbox` read marks
   every returned row. Both queries use only the caller’s scoped inbox.
2. `Session::wake` defers wakes while a session starts or runs a turn. A queued report takes
   priority over a watch, then a message. Once idle, ordinary wakes count against the group's
   cap. Fresh reports are exempt in every mode, and watch results are exempt in Auto and Full.
   If a woken turn fails with a report still unread, its retry uses the ordinary budget.
   A known quota reset delays that retry in Auto and Full. The wake keeps the owner's Auto or
   Full mode if the agent is already in it. Otherwise it uses Ask. If a switch is needed, the
   backend must acknowledge it before the session records `Item::Woken` and sends `WAKE`.
3. While a wake is pending or running, the session suspends always-rules and holds settings.
   A refusal aborts the wake. After 10 seconds without acknowledgement, the session retries once.
   A second timeout leaves the message unread, returns queued prompts and leaves the session idle. A later mode change away from the wake's mode cancels
   the woken turn. Once idle with no wake due, `unwake` restores the owner's mode and applies held settings.
4. `stop` holds all wakes, including report and watch wakes. During startup it returns queued prompts and
   uses the selected backend's capabilities to decide whether to close the chat. A user's prompt in
   any group member releases the hold and clears the count.
5. Registering a watch enables wake for its watcher. `watch` observes the `Proc` entity, or holds an `Interest` in `forge::pipelines(repo)`, reloads
   it every 10 s and reads only loads made after registration. An explicit id waits for that
   pipeline to end. Without an id, the first fresh list sets the lowest eligible id to its
   newest id if that pipeline is running, or the following id if it has ended. Three consecutive
   load failures deliver the error. Each watch delivers once.
6. Chat menu actions go through the scoped chat command. The serving kernel checks the current
   session entry and queues the edit with the inbox writer. The subscription carries group
   membership, relevant inboxes and watches, and active workers. The session room and chat menu
   observe `Messages::global(cx)` and read the view for their own scope.

## Gotchas
- A cursor follows a message ID in delivery order as messages arrive or become read. Pass
  `all: true` to replay previously completed rows. Retries preserve the furthest delivered byte.
  A partial cursor requires the preceding text to have been read and can replay the final part after completion.
- Inboxes, groups and wake preferences follow conversation IDs across tab closes and app restarts.
  Deleting a conversation clears its own inbox and membership. Wake counts and watches live in memory.
- Groups can span workspaces on the same host. A subscription includes the host's group roster
  for the Join menu and inboxes for the workspace's conversations, active plans and groupmates.
- Report wakes honor the recipient's wake setting. A conversation that resumes with wake enabled
  can pick up an unread report received while its agent was closed.
- A wake that changes mode requires an acknowledged in-session switch. In Auto or Full,
  the woken turn's action cards are allowed at once (`Session::free` reads the live mode).

## Tests
- `crates/kernel/src/host/tests.rs` covers partial retries across reload, arrivals, scoped cursors,
  metadata-only reads and refused responses. The executor tests page a queue over 256 KiB.
- `crates/kernel/src/inbox/tests.rs` on `fake_claude` (`fake-wake:`, `reply`, `bash`): a message is
  a tool result and never prompt text; wake only with wake on, and after a busy turn; the sixth
  woken turn held until a user turn; always-rules suspended; `edits` asked in and back after; `auto` woken in
  `auto` with its `define` card allowed at once; `full` woken in `full`; a
  frame in another mode stops the turn; two sessions finish one change and one Stop ends both; a
  process ready in Auto wakes its watcher at the cap. Pipeline tests cover exact ids,
  transient and repeated errors, and delivery once.
- The same tests cover a reload, a report save failure and retry, a report waking at the cap, and a
  resumed receiver waking for an unread report.
- Codex and Antigravity tests cover confirmed wakes asking from Edits, in Auto from Auto, and
  previous mode restoration.
  The direct Codex test covers a refused switch. The adapter test covers a missing acknowledgement
  on both attempts, the returned prompt, and a successful retry. A hibernation test checks that an ordinary wake survives the reopen.
- `crates/app/tests/chat.rs` checks the message menu after reopening a chat and the inbox after a
  delayed wake acknowledgement. Its loopback chat creates a group and changes its wake preference
  from the host mirror.
- `crates/app/tests/session_room.rs` covers a group message visible in the room and saved on disk,
  with a live process watch alongside it.
- Run: `cargo test -p detached-kernel inbox::`.
