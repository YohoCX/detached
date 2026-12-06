---
checked: 2026-12-07
covers:
  - crates/kernel/src/waiting.rs
  - crates/app/src/waiting.rs
  - crates/app/src/shell/data.rs
  - crates/app/src/shell/popups/ask_sheet.rs
  - crates/app/src/shell/popups/waiting_hud.rs
---
# kernel::waiting

## Purpose

One observable queue of pending asks and ready Council fixes, local and from paired hosts. Needs
you (Overview, Cmd+J sheet, HUD), the switcher, the session room and the macOS Dock badge read it.
Stale docs stay on the Docs page ([decision](../../../decisions/2026-12-03-stale-docs-off-needs-you.md)).

## Public API

- `Waiting::global(cx)` is the entity to observe; `Waiting::get(cx)` borrows it.
- `entries()` lists `Entry` (checkout, `Kind::Ask` or `Kind::Fix`, remote `scope`, worksets).
- `ask(id)` / `ask_in(scope, id)` find an ask by its host id; `has_ask(entity_id)` flags a session.
- `places(repo)`, `checkouts(workspace, session)` and `rounds(repo, cx)` map checkouts to their
  workspace/session places and loaded Council rounds.
- App helpers in `crates/app/src/waiting.rs` (`label`, `key`, `here`, `in_session`, `open`,
  machine pills and filters) keep rows consistent across views.

## Flow

1. A session adds an ask (`ask_added`) when it keeps the reply; the first accepted answer, Stop,
   turn end, session end or release removes it. `Session::answer` and `answer_questions` use its id.
2. The workspace rescan feeds `set_checkouts`: main checkouts plus usable members of visible
   sessions across workspaces. Each path is loaded once and holds a Council rounds `Interest`, even
   with no window.
3. A rounds reload (or `fix_changed`) rebuilds that checkout's Fix rows: tracked fixes whose
   re-check passed and that await merge or discard.
4. For each host subscription, `capture` sends rows by workspace and entry id, plus snapshots of
   asking sessions no chat projects; the client's `project` rebuilds them, and `clear_scope` drops them.
5. The sheet answers permissions (Deny, Always allow, Allow once) and questions in place, merges
   or dismisses a ready fix, or opens the entry in its owning workspace and session through
   `Workspace::show_in_scope`. Fix actions go to the serving workspace, which rechecks the record.
6. `waiting_hud::refresh` runs on every queue change: it updates the Dock badge (waiting items
   plus unseen chat completions and failures) and, while Detached is inactive, alerts new rows.
7. A new chat ask posts a system notification naming host and chat; clicking opens that chat.
   Rows without a chat, and local chat asks, open the non-activating HUD. On Wayland, or if the HUD
   fails, rows without a chat post one "Needs you" notification that opens the sheet.

## Gotchas

- An ask holds a weak session reference; its full input and questions live in the chat feed.
- A remote row only alerts once that host's snapshot generation is already known, so a reconnect
  baselines silently and later live rows alert.
- Remote answers re-resolve the host's current entry and check workspace and session-entry id
  before consuming the reply; one answer wins across clients.
- An older host still sends stale-doc rows; they decode and are dropped.
- Background alerts follow the `waiting.desktopAlerts` UI state, toggled in Appearance.
- The HUD closes when the queue clears, the main window takes focus or, on macOS, on a click in
  another app.
- Agent exit, failed start, lost trust and failed turns mark a chat failed for the badge; Stop
  does not. A visible chat tab in the active main window marks it seen.

## Tests

- `crates/kernel/src/session/tests.rs`: `two_asks_in_one_acp_session_have_own_ids_and_stale_or_duplicate_answers_are_refused`,
  `remote_chat_commands_race_by_ask_id_and_reject_an_old_restore`,
  `cancel_ends_the_turn_even_before_its_prompt_went_out_and_answers_its_asks`.
- `crates/kernel/src/council/tests/fixes.rs`: Fix readiness and removal on discard.
- `crates/kernel/src/waiting.rs`: `an_older_hosts_stale_doc_row_still_decodes`.
- `crates/app/tests/popups.rs`: the ask sheet's full input, stable selection, multi-choice and
  custom answers, and `the_background_hud_answers_and_goes_away_when_the_queue_clears`.
- `crates/app/tests/shell_overview.rs`: `needs_you_shows_live_asks_with_inline_actions_and_cmd_j`;
  `crates/app/tests/sessions.rs`: `a_waiting_chat_appears_in_its_overview_and_the_global_queue`.
- `crates/app/tests/remote.rs`: `remote_waiting_alert_opens_the_chat_and_reconnect_baselines_waiting`
  and the `needs.filter` machine filter; `crates/app/tests/settings.rs`:
  `background_needs_you_alerts_can_be_turned_off`; `crates/app/tests/docs.rs` keeps stale docs off.
- Run: `make check`, or `make ui-test t=popups`.
