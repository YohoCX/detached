---
covers:
  - crates/kernel/src/waiting.rs
  - crates/app/src/waiting.rs
  - crates/app/src/shell/data.rs
  - crates/app/src/shell/popups/ask_sheet.rs
  - crates/app/src/shell/popups/waiting_hud.rs
---
# kernel::waiting

## Purpose

The host keeps one observable queue of pending asks and ready Council fixes. Stale docs show
only on the Docs page ([decision](../../../decisions/2026-12-03-stale-docs-off-needs-you.md)).
The Needs you sheet and HUD, Overview, the session switcher, and the macOS Dock badge read it.

## Public API

- `Waiting::global(cx)` returns the entity to observe. `Waiting::get(cx)` borrows its current data.
- `Waiting::entries()` lists `Entry` values, with a checkout path and an `Ask` or `Fix` kind.
- `Waiting::ask(id)` resolves a pending ask by its host-generated ID.
  `Waiting::ask_in(scope, id)` looks up an ask in a particular machine and workspace.
- `Waiting::has_ask(entity_id)` gives the waiting flag for an agent session, for chat summaries and R1.
- `Waiting::places(repo)` lists the workspace and session pairs that can open a checkout.
- `Waiting::rounds(repo, cx)` reads a checkout's loaded Council rounds.
  `Waiting::checkouts(workspace, session)` lists the checkouts in a place.
- App helpers `label`, `key`, `here`, and `open` share row labels, identity, scope, and navigation
  across the switcher, shell Overview, and session room.

## Flow

1. The session indexes an ask when it keeps the reply. The first accepted answer, Stop, turn end,
   session end or release removes it. The index exposes the id used by `Session::answer` and
   `Session::answer_questions`. Remote answers look up the host's current entry and verify the
   workspace and session-entry ID before consuming its reply.
2. The workspace rescan lists main checkouts and usable worktrees of visible sessions across
   workspaces. The index holds their Council rounds resources even with no window.
   It uses the workspace's resolved checkout key when subscribing to Council history.
3. A Council reload contributes tracked fixes with a passing re-check that are awaiting
   disposition.
4. The shell Overview, Cmd+J ask sheet, Cmd+K switcher, HUD and Dock badge read the global queue.
   Overview and the ask sheet show machine pills when there are remote hosts. The Overview rail
   filters its Needs you cards by machine and shows each machine's waiting count.
   The switcher puts waiting entries above recent tabs and avoids repeating those chats in its
   empty-query list. The session room filters by workspace and session. The sheet can answer
   permissions and questions in place, merge or dismiss a ready fix, or open an entry in its own workspace and session. Opening a chat in another session restores
   that session's layout and selects the requested chat tab (`crates/kernel/src/workspace.rs:563`).
   Permission actions use Deny, Always allow and Allow once across the Overview, sheet and chat.
   The sheet shows question choices as chips with inline descriptions and submits through Send answer.
5. The sheet keeps its selected entry by key when the queue changes. It reads the whole input and
   Always scope from that ask's feed item. A Fix row carries the branch and reviewed commit.
   Its actions go to the serving workspace, which rechecks the record before merging or discarding.
6. A new chat ask while Detached is inactive posts a system notification. Remote alerts name the
   host and chat topic with a permission or question summary. Clicking activates Detached and
   opens the chat by host and chat ID, in its owning workspace and session. Local chat asks and
   waiting items without a chat also use the non-activating HUD where available. On Wayland,
   items without a chat post a system notification that opens the sheet. Settings › Appearance
   controls background Needs you alerts.
7. The macOS Dock badge totals waiting items and unseen chat completions and failures. Agent
   exits, failed starts, lost trust and failed turns mark a chat as failed. Stop is neutral.
   A visible chat tab in the active main window marks its completion or failure as seen.
   Overview shows the active workspace’s working and completed chats with their last message,
   session and a link to the tab. Working now lists that workspace’s chats, workers, Councils
   and fixes. An amber dot marks a turn waiting for an answer.
8. Each host subscription projects waiting rows by workspace and entry ID. An ask uses its
   mirrored chat's session when available. A standalone ask projects the passive session needed
   to draw its card. The opening snapshot on each connection fills the queue and sets the
   notification baseline. New waiting rows from the live feed can alert after that.

## Gotchas

- An ask holds a weak reference to its session. Its full input and questions live in the feed.
  Remote rows carry their scope and worksets for navigation and routing.
- An older host still sends stale-doc rows; the client decodes and drops them.
- Several workspaces can share a checkout. The index loads it once per path and keeps its places.
- The HUD closes when the queue clears or the main window takes focus. On macOS, a click in
  another app also dismisses it.

## Tests

- `crates/kernel/src/session/tests.rs` covers concurrent asks, rejected stale answers and removal
  on answer, cancel and release. Its loopback case reconnects two clients to the same waiting
  turn and verifies that one answer wins. `crates/kernel/src/council/tests/fixes.rs` covers Fix readiness
  and removal on discard.
- `crates/app/tests/sessions.rs` covers Overview, the switcher and Cmd+J across sessions.
  `crates/app/tests/docs.rs` checks a stale doc stays off the queue. `crates/app/tests/popups.rs` covers the full permission input, stable selection,
  multi-choice and custom answers, and HUD dismissal after the queue clears.
  `crates/app/tests/council.rs` covers removal on merge. `crates/app/tests/shell_overview.rs`
  covers working and done chats scoped to the active workspace.
  `crates/app/tests/settings.rs` covers saving the background-alert preference.
  `crates/app/tests/remote.rs` checks machine filtering, notification clicks from
  another workspace, and a silent reconnect followed by a live alert.
