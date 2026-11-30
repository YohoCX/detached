# crates/app/src/chat

## Purpose

The chat tab holds the conversation and its settings. The kernel manages agent sessions and
their lifetime, and the terminal can take over a Claude or Codex conversation.

## Public API

- `chat::session(repo, n, cx)` gets or creates a chat tab's state.
- `chat::resume(cwd, provider, id, cx)` shows a conversation already open or loads its passive history.
- `Session::set_visible(visible, cx)` controls the idle timer for a chat's agent.
- `reserve_terminal(id, cx)` waits for the agent to close and reserves the conversation until
  `release_terminal(id, cx)`.

## Flow

New mission on the title bar, Overview, or Cmd+N saves a new empty session and opens its first
chat tab (`crates/app/src/chat/mod.rs:212`). The tab owns the conversation and its scratch path.
The session appears in the Sessions rail and Overview when it has a repository. Until then,
Cmd+K can return to its open chat tab after a session switch. Closing its last tab returns to
Main checkouts.

1. Restart opens a new agent with the chat's folder, settings and existing conversation ID.
   The feed retains the earlier turns.
2. An idle chat off screen for 30 minutes closes its agent. A queued turn, an unanswered ask
   or a running background task keeps it open. Showing the tab or an enabled inbox wake starts
   the agent on the same conversation.
   With Keep awake set to Auto, running and queued turns and unanswered asks hold the
   [host's idle-sleep inhibitor](../../core/src/os/sleep.md) across sessions, even without a window.
3. Continue in terminal opens the configured provider CLI in the chat's folder using
   `claude --resume <id>` or `codex resume <id>`. The agent closes before the CLI starts.
4. On CLI exit the chat appends new transcript rows and allows prompts again.
   Chats can also open conversations created from the CLI.
5. A named session's room uses its existing chat for quick prompts and Chat only. If the session
   has no chat, it gives the new conversation its own scratch directory.
6. When Settings › Agents is set to Ask, `work` shows the checkout and full brief in the
   conductor's chat. The card shows the supplied scope and the estimate from comparable runs
   when available. Assembly confirmations can show the proposed scope before any repo is added.
   A worker's permission requests appear in Needs you. Opening a worker's question can show its
   live conversation in a tab in the owning session.
7. While a chat runs a turn or a background task, the room and Working now show its
   [process-tree CPU and memory](../../kernel/src/session/resources.md) when available.
8. The composer reads saved quota windows for its live account, or the last opened account
   for a new chat. A wide composer shows the weekly limit inline. More shows the other
   windows and reset times. The Overview rail uses the same widget and quota store.

## Gotchas

- An active tab in any visible pane counts as on screen, including an unfocused pane. In Chat
  only, the displayed chat counts as on screen.
- Detached holds the conversation while the CLI is open. The CLI uses its own interactive
  permission and project settings.
- If the provider rewrites the earlier transcript during the terminal session, close the chat
  and reopen it from Chats to load the updated history.

## Tests

`crates/kernel/src/session/tests.rs` exercises the timer and the handoff's close and resume
ordering. `crates/app/tests/chat.rs` covers Restart, reopening a hibernated tab, and bringing
terminal transcript additions back into chat. `crates/app/tests/session_room.rs` covers the room's
first prompt creating a session chat.
`crates/app/tests/shell_overview.rs` checks opening and switching back to an empty mission's
chat tab. The assembly test in `crates/app/tests/chat.rs` checks that adding the first repository
opens up the session Overview while keeping the same chat selected.
`crates/app/tests/chat.rs` also covers the worker card's scope and five-run estimate threshold,
a declined launch and a report in the conductor's inbox.
It checks reported quota windows in the composer at different widths and an account with no readings.
