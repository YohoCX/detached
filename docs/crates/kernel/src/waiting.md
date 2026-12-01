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

The host keeps one observable queue of pending asks, ready Council fixes and stale docs.
The Needs you sheet and HUD, Overview, the session switcher, and the macOS Dock badge read it.

## Public API

- `Waiting::global(cx)` returns the entity to observe. `Waiting::get(cx)` borrows its current data.
- `Waiting::entries()` lists `Entry` values, with a checkout path and an `Ask`, `Fix` or `Doc` kind.
- `Waiting::ask(id)` resolves a pending ask by its host-generated ID.
  `Waiting::ask_in(scope, id)` looks up an ask in a particular machine and workspace.
- `Waiting::has_ask(entity_id)` gives the waiting flag for an agent session, for chat summaries and R1.
- `Waiting::places(repo)` lists the workspace and session pairs that can open a checkout.
- `Waiting::docs(repo, cx)` and `Waiting::rounds(repo, cx)` read the loaded checkout details.
  `Waiting::checkouts(workspace, session)` lists the checkouts in a place.
- App helpers `label`, `key`, `here`, and `open` share row labels, identity, scope, and navigation
  across the switcher, shell Overview, and session room.

## Flow

1. The session indexes an ask when it keeps the reply. The first accepted answer, Stop, turn end,
   session end or release removes it. The index exposes the id used by `Session::answer` and
   `Session::answer_questions`. Remote answers look up the host's current entry and verify the
   workspace and session-entry ID before consuming its reply.
2. The workspace rescan lists main checkouts and usable worktrees of visible sessions across
   workspaces. The index holds their docs and Council rounds resources even with no window.
   It uses the workspace's resolved checkout key when subscribing to Council history.
3. A docs reload contributes each path whose covered files have newer commits. A Council reload
   contributes tracked fixes with a passing re-check that are awaiting disposition.
4. The shell Overview, Cmd+J ask sheet, Cmd+K switcher, HUD and Dock badge read the global queue.
   Overview and the ask sheet show machine pills when there are remote hosts. The Overview rail
   filters its Needs you cards by machine and shows each machine's waiting count.
   The switcher puts waiting entries above recent tabs and avoids repeating those chats in its
   empty-query list. The session room filters by workspace and session. The sheet can answer
   permissions and questions in place, merge or dismiss a ready fix, update or ignore a stale doc,
   or open an entry in its own workspace and session. Opening a chat in another session restores
   that session's layout and selects the requested chat tab (`crates/kernel/src/workspace.rs:354`).
   Overview and Cmd+J show other waiting items first, then stale docs grouped by checkout and
   host scope. Each group leads with the doc with the most newer commits. The muted count row
   reveals the rest in place and becomes Show fewer. Left and Right in Cmd+J skip hidden docs
   and select the count row, where Enter toggles it. Expansion lives in each view and the
   waiting counts include hidden docs.
   Permission actions use Deny, Always allow and Allow once across the Overview, sheet and chat.
   The sheet shows question choices as chips with inline descriptions and submits through Send answer.
5. The sheet keeps its selected entry by key when the queue changes. It reads the whole input and
   Always scope from that ask's feed item. A Fix row carries the branch and reviewed commit.
   Its actions go to the serving workspace, which rechecks the record before merging or discarding.
   A stale-doc row carries its covered paths, newer commit count and latest subject for Needs you
   and the event popover. Update doc resolves the current details on the owning machine.
6. A new chat ask while Detached is inactive posts a system notification. Remote alerts name the
   host and chat topic with a permission or question summary. Clicking activates Detached and
   opens the chat by host and chat ID, in its owning workspace and session. Local chat asks and
   waiting items without a chat also use the non-activating HUD where available. On Wayland,
   items without a chat post a system notification that opens the sheet. Settings › Appearance
   controls background Needs you alerts.
7. The macOS Dock badge totals waiting items and unseen chat completions. A finished chat is seen
   when its tab is visible in the active main window. Overview lists working and done chats across
   workspaces, with their last message and a link back to the tab. An amber dot in Working now marks
   a turn waiting for an answer.
8. Each host subscription projects waiting rows by workspace and entry ID. An ask uses its
   mirrored chat's session when available. A standalone ask projects the passive session needed
   to draw its card. The opening snapshot on each connection fills the queue and sets the
   notification baseline. New waiting rows from the live feed can alert after that.

## Gotchas

- An ask holds a weak reference to its session. Its full input and questions live in the feed.
  Remote rows carry their scope and worksets for navigation and routing.
- Docs staleness is based on commits. Ignore hides a stale doc in the window's shell views and
  desktop alerts. The global index tracks it until the doc is current. Advisory suggestions stay
  in the feed.
- Several workspaces can share a checkout. The index loads it once per path and keeps its places.
- The HUD closes when the queue clears or the main window takes focus. On macOS, a click in
  another app also dismisses it.

## Tests

- `crates/kernel/src/session/tests.rs` covers concurrent asks, rejected stale answers and removal
  on answer, cancel and release. Its loopback case reconnects two clients to the same waiting
  turn and verifies that one answer wins. `crates/kernel/src/council/tests/fixes.rs` covers Fix readiness
  and removal on discard.
- `crates/app/tests/sessions.rs` covers Overview, the switcher and Cmd+J across sessions.
  `crates/app/tests/docs.rs` covers cross-workspace stale doc navigation and clearing after a
  doc update. `crates/app/tests/popups.rs` covers the full permission input, stable selection,
  multi-choice and custom answers, and HUD dismissal after the queue clears.
  `crates/app/tests/council.rs` covers removal on merge. `crates/app/tests/shell_overview.rs`
  covers working and done chats from another workspace and stale-doc grouping in both views.
  `crates/app/tests/settings.rs` covers saving the background-alert preference.
  `crates/app/tests/remote.rs` checks the same stale-doc
  details in the home and remote event popovers, machine filtering, notification clicks from
  another workspace, and a silent reconnect followed by a live alert.
