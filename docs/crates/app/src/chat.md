---
checked: 2026-12-07
covers:
  - crates/app/src/chat
  - crates/kernel/src/chat.rs
  - crates/kernel/src/session.rs
  - crates/core/src/chat_index.rs
---
# crates/app/src/chat

## Purpose

The kernel owns each conversation (`kernel::chat::Chat`, a chain of `Session`s), its settings and
its owner session. The app's chat tab draws the feed and composer, lists a session's chats and
hands a local Claude or Codex conversation to a terminal tab.

## Public API

- `chat::session(repo, n, cx)` gets or creates a local chat. Its owner is the session whose scratch
  folder or member worktree holds `repo`, else the current one ([decision](../../../decisions/2026-12-03-chat-identity.md)).
- `chat::find(repo, n, cx)` finds the current session's chat only; `chat::tab_session` also
  creates and `kernel::chat::restore`s one for a mounted tab. `chat::show_chat` shows a chat in its owner's session.
- `chat::chats_of(scope, session, cx)` returns `SessionChat`s: tabs, untabbed chats and, locally,
  the index's past chats (`past_only`), with `key`, `title`, `state`, `open`.
- `kernel::chat::local(workspace, workset, repo, n, checkouts, cx)` opens a chat on a host;
  `by_id` resolves a live chat or its mirror, `by_host_id` a mirror from any workspace.
- `kernel::chat::placed(workspace, session, cx)` lists the index's conversations for a session,
  newest first.
- `Chat::feed` joins the session chain for rendering; `Session::entry_id()` names an entry apart
  from the provider's conversation id.
- `chat::resume(cwd, provider, id, cx)` shows an open conversation or loads its passive history.
- `kernel::session::reserve_terminal(id, cx)` waits for the agent to close and holds the
  conversation until `release_terminal(id, cx)`.

## Flow

1. New mission (title bar, Overview, Cmd+N) saves an empty session and opens its first chat tab;
   the rail, Overview and Cmd+K list it at once. Closing its last tab returns to Main.
2. Restart opens a new agent on the same folder, settings and conversation id; the feed keeps
   earlier turns. In Auto or Full a crashed chat or `work` worker restarts after 5, 10 and 20 s,
   at most 3 times in 10 minutes (`RESTARTS`, `RESTART_WINDOW`), keeping its queue; a cut turn continues.
   A message the agent did not hear goes to it again, also after a Restart by hand.
3. On a quota failure with a known reset, Auto and Full wait, continue the turn, then send the
   queue; Stop cancels. A crash keeps the deadline. A refusal returns the queue to the composer.
4. A chat off screen and idle for 30 minutes closes its agent; a queued turn, open ask or running
   background task keeps it. Showing the tab or an inbox wake restarts it on the same conversation.
5. Keep awake = Auto: running or queued turns and open asks hold the
   [idle-sleep inhibitor](../../core/src/os/sleep.md), even with no window.
6. Continue in terminal closes the agent, runs `claude --resume <id>` or `codex resume <id>` in the
   chat's folder, and on exit appends the new transcript rows and re-enables prompts.
7. `Chat::submit` numbers attachments (`Image N`, `File N · name`) and copies each to
   `<data>/chats/<chat id>/<n>-<name>` (`Chip::saved`); clicking one opens Quick Look.
8. With Settings › Agents on Ask, `work` shows a card with checkout, brief, scope and an estimate
   from comparable runs. In Auto or Full these cards (and Council, `define`) are answered at
   once as "allowed automatically". Worker permission requests go to Needs you.
9. Restore previews belong to a turn's change entry and have their own ids; confirming a stale
   one is refused, and a checkout changed since preview gets a fresh plan to approve.
10. Each local chat writes conversation, owner, tab, title, mode, model and effort to the host's
    index (`core::chat_index`, `Home`). Index saves and reloads run in order. A tab mounted
    without a chat binds the conversation the index places on that session, folder and number.
11. Closing a tab keeps the chat registered under its owner (an empty one closes). End in the
    Chats list, deletion or archiving the session end it; Resume rebuilds archived tabs.
12. A host workspace's Chats list and tabs read passive mirrors through the same accessors.
    Closing a mirrored tab leaves the host chat running. File links and `@` resolve on the chat's machine.
13. The composer shows saved quota windows for its account (the last opened one for a new chat):
    the 5-hour and weekly limits inline when wide, the rest under More.
14. Question cards page one question at a time; Next, a single pick and Enter in "Other…" go to
    the next unanswered one, and Skip reads "Skip all".

## Gotchas

- The index's first read homes pre-existing chats to the session of their folder and writes a
  `.chat-homes` marker; unmatched ones stay homeless.
- Any pane's active tab counts as on screen, focused or not; in Chat only, the shown chat does.
- Chat ids and entry ids are stable on the host; a resume keeps the chat id and adds an entry,
  and a mirror reuses its entities when ids recur.
- Remote drafts are kept per machine, workspace, mission, folder and tab number, and go with the
  conversation when it ends. An offline composer pauses sending
  and clears once the mirror reports the prompt sent; reconnect never resends a draft. When the host began
  anew, the view stays with its box until its chat is there again; Enter meanwhile, or while a file is
  read, waits and goes then. The host keeps the
  receipts of the last 32 messages that the agent has, so Try again after its restart sends none twice.
  See the [outgoing row and receipt](../../../decisions/2026-12-07-remote-reconnect.md#remote-send-in-the-desktop-090-candidate).
- While the CLI is open Detached holds the conversation; the CLI uses its own permissions. If it
  rewrites earlier history, reopen the chat from Chats to reload it.
- Overview, Working now and the Chats list show the active workspace only; Needs you and
  notifications reach every workspace.
- Stop stays enabled while a worker or plan in the chat's group runs, even if the conductor is idle.
  The [session navigation decision](../../../decisions/2026-12-09-session-navigation.md)
  describes where to find workers and saved reports.

## Tests

- `crates/app/tests/person/chats.rs`, `messages.rs`, `composer.rs`, `answers.rs`, `asks.rs`: what one writes and what
  the agent says. `workers.rs`, `rounds.rs`, `agents.rs`: its workers, its rounds, how an agent ends and comes back.
- `crates/app/tests/person/past.rs`, `tabs.rs`: restored tabs, archive and Resume.
- `crates/kernel/src/session/tests.rs` and `tests/resilience.rs`: idle timer, handoff order,
  host vs. mirror feeds, stale restores, bounded restarts. `crates/core/src/chat_index.rs` unit tests.
- Run: `make ui-test t=chats`, `cargo test -p detached-kernel session`.
