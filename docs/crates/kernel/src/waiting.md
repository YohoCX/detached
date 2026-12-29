---
checked: 2026-12-23
covers:
  - crates/kernel/src/waiting.rs
  - crates/app/src/waiting.rs
  - crates/app/src/shell/data.rs
  - crates/app/src/today/asks.rs
  - crates/app/src/shell/popups/alerts.rs
---
# kernel::waiting

## Purpose

One observable queue of pending asks and ready Council fixes, local and from paired hosts. Home
(Cmd+J), the menu's missions and the switcher read it. `today::needs` adds what is stuck to it: failed chats,
paused Councils and waiting tasks; Home, the Dock badge, notifications and Machines count that one list.
Stale docs stay on the Docs page ([decision](../../../decisions/2026-12-03-stale-docs-off-needs-you.md)).

## Public API

- `Waiting::global(cx)` is the entity to observe; `Waiting::get(cx)` borrows it.
- `entries()` lists `Entry` (checkout, `Kind::Ask` or `Kind::Fix`, remote `scope`, worksets).
- `ask(id)` / `ask_in(scope, id)` find an ask by its host id; `has_ask(entity_id)` flags a session.
- `places(repo)`, `checkouts(workspace, session)` and `rounds(repo, cx)` map checkouts to their
  workspace/session places and loaded Council rounds.
- App helpers in `crates/app/src/waiting.rs` (`label`, `key`, `here`, `in_session`, `open`,
  machine names and filters) keep rows consistent across views.

## Flow

1. A session adds an ask (`ask_added`) when it keeps the reply; the first accepted answer, Stop,
   turn end, session end or release removes it. `Session::answer` and `answer_questions` use its id.
2. The workspace rescan feeds `set_checkouts`: main checkouts plus usable members of visible
   sessions across workspaces. Each main repository holds one shared Council rounds `Interest`,
   evicted when removed, even with no window.
3. A rounds reload (or `fix_changed`) rebuilds that checkout's Fix rows: tracked fixes whose
   re-check passed and that await merge or discard.
4. For each host subscription, `capture` sends rows by workspace and entry id, plus snapshots of
   asking sessions no chat projects; the client's `project` rebuilds them, and `clear_scope` drops them.
5. Home answers permissions (Deny, Always allow, Allow once) and questions in place, takes a ready fix or
   throws it away with the buttons of its page, or opens the entry in its owning workspace and session through
   `Workspace::show_in_scope`. Fix actions go to the serving workspace, which rechecks the record.
6. `alerts::refresh` runs on every change of the queue, the chats, the Councils and the tasks: the Dock badge is
   the number on Home and, while no window is in front, new rows are told. An ask that came in front is told
   once the person leaves; other rows seen in front are not.
7. A new chat ask posts a system notification naming host and chat; clicking opens that chat.
   Rows without a chat post one "Needs you" notification that opens Home. Each is taken back when all that
   waits behind it is answered, or when a window comes forward.
8. Failed notices, and done ones when Settings say so, are told too; clicking leads to their window.

## Gotchas

- An ask holds a weak session reference; its full input and questions live in the chat feed.
- What waits in the first snapshot of a host is not told. After a break of the line, what is new since is.
- Remote answers re-resolve the host's current entry and check workspace and session-entry id
  before consuming the reply; one answer wins across clients.
- An older host still sends stale-doc rows; they decode and are dropped.
- Background alerts follow Settings > Notifications (`settings::tell`).

## Tests

- `crates/kernel/src/session/tests.rs`: `two_asks_in_one_acp_session_have_own_ids_and_stale_or_duplicate_answers_are_refused`,
  `remote_chat_commands_race_by_ask_id_and_reject_an_old_restore`,
  `cancel_ends_the_turn_even_before_its_prompt_went_out_and_answers_its_asks`.
- `crates/kernel/src/council/tests/fixes.rs`: Fix readiness and removal on discard.
- `crates/kernel/src/waiting.rs`: `an_older_hosts_stale_doc_row_still_decodes`.
- `crates/app/tests/person/home.rs`: `what_agents_of_two_missions_ask_is_answered_on_home`.
- `crates/app/tests/person/machines.rs`: `what_a_machine_wants_is_told_here`; `crates/app/tests/person/past.rs`:
  `alerts_an_older_version_had_turned_off_stay_off`.
- Run: `make check`.
