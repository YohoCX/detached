---
checked: 2026-12-03
---
# crates/app/src/chat

## Purpose

The kernel owns each conversation, its settings and its sessions. The chat tab holds the
composer and supports handing a local Claude or Codex conversation to a terminal tab.

## Public API

- `chat::session(repo, n, cx)` gets or creates a local kernel chat. Its owner is the session
  whose scratch folder or member worktree holds `repo`, else the current one
  ([decision](../../../decisions/2026-12-03-chat-identity.md)).
- `chat::find(repo, n, cx)` finds the current session's chat only; `kernel::chat::find` matches
  the owner exactly, a chat without one being Main's. `chat::show_chat(chat, cx)` shows a chat a
  caller holds in its owner's session.
- `chat::chats_of(scope, session, cx)` lists a session's tabs, its chats without a tab and its
  past chats from the index, each with `key`, `title`, `state` and `open`.
- `kernel::chat::placed(workspace, session, cx)` reads the past chats the index places in a
  session. `kernel::chat::restore(chat, cx)` makes a restored tab's chat show its conversation.
- `kernel::chat::local(workspace, workset, repo, n, checkouts, cx)` opens a chat on a host.
  `kernel::chat::by_id(scope, id, cx)` resolves the same live chat or its client mirror.
  `kernel::chat::by_host_id(host, id, cx)` resolves a mirror for notification clicks from any workspace.
- `Chat::feed(cx)` combines the session chain for rendering. `Session::entry_id()` identifies
  each entry independently of the provider's conversation ID.
- `chat::resume(cwd, provider, id, cx)` shows a conversation already open or loads its passive history.
- `Session::set_visible(visible, cx)` controls the idle timer for a chat's agent.
- `reserve_terminal(id, cx)` waits for the agent to close and reserves the conversation until
  `release_terminal(id, cx)`.

## Flow

New mission on the title bar, Overview, or Cmd+N saves a new empty session and opens its first
chat tab. The kernel chat keeps its scratch path and workset when the window switches away.
The Sessions rail, Overview and Cmd+K list the mission immediately. The rail selects the mission and
lists its chat tabs beneath it. Closing its last tab returns to Main checkouts. The breadcrumb shows
the chat title and “No repos attached.”

1. Restart opens a new agent with the chat's folder, settings and existing conversation ID.
   The feed retains the earlier turns. In Auto or Full a chat or `work` worker whose agent
   exits restarts by itself after 5, 10 and 20 s, at most 3 times in 10 minutes, keeping its
   queue. A cut turn continues on restart. After the last attempt the chat stays Failed.
   On a quota failure with a known reset, Auto and Full wait until that time, continue the turn,
   then send queued prompts. Stop cancels the wait. Auto and Full also send the next queued prompt
   when a turn reaches its token or request limit. A crash during a quota wait preserves its deadline. A refusal returns the queue to the composer.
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
   has no chat, it gives the new conversation its own scratch directory. The Session room button
   in Chat only selects the session's room tab. An empty mission returns to its chat tab.
   The room and explorer use `chats_of` for the session's tabs and registered chats, including
   mirrored chats on a paired host. Locally they also list past conversations from the index and
   reopen them in their session. `chat::name_of` names a plan step's worker by its item.
   The left rail lists no empty chat but the conductor, nests each worker under its conductor
   (`SessionChat::nested`) and expands a session on its chevron or for Waiting or Failed.
6. When Settings › Agents is set to Ask, `work` shows the checkout and full brief in the
   conductor's chat. The card shows the supplied scope and the estimate from comparable runs
   when available. Assembly confirmations can show the proposed scope before any repo is added.
   In the chat's Auto or Full mode these cards (and Council, loop and new `define` cards) are
   answered at once and read "allowed automatically". A `define` card shows its input unfolded.
   A worker's permission requests appear in Needs you. Opening a worker's question can show its
   live conversation in a tab in the owning session.
7. A host workspace's Chats list and tabs use the same kernel read accessors on passive mirrors.
   The feed includes the ask ID, full tool input, checkout, workset and Always scope.
   Closing the mirrored tab leaves the host chat running. Ending a local chat closes its tab.
   Archiving its session keeps the layout for Resume. File links and `@` suggestions resolve
   on the chat's machine. Chats and Archive read history and transcripts through scoped resources
   and calls. Archive groups transcripts by session and opens them read-only. Expanding an archived
   session preserves its archived state. Clear deletes only the listed Detached-created archived
   chats in Before sessions. The Chats menu disables Archive while the conversation is busy.
8. The host accepts prompts with images, inline text files and host file references. An offline
   composer keeps its draft and pauses sending. It clears the submitted draft when the mirror
   reports that prompt as sent. A returned prompt stays in the draft. If the reply drops, a
   fresh snapshot can still confirm the send.
9. Restore previews belong to a turn's change entry and have their own IDs. A confirmation for
   an older preview is refused. If the checkout changed since preview, the host shows a fresh plan
   for approval. Both the transcript and the session room use the same command.
10. The message menu reads groups and wake preference from the chat's workspace and sends edits
    to its serving kernel. Stop stays available while a worker or plan in the chat's group is
    active, including while the conductor is idle.
11. While a chat runs a turn or a background task, the room and Working now show its
   [process-tree CPU and memory](../../kernel/src/session/resources.md) when available.
12. The composer reads saved quota windows for its live account, or the last opened account
   for a new chat. A wide composer shows the weekly limit inline. More shows the other
   windows and reset times. The Overview rail uses the same widget and quota store.
13. Question cards show choices as chips with inline descriptions. Send answer is enabled once
    every question has a response. A submitted question is marked “answered” in the feed.
    Several questions show one per page; until all are answered, Next, a single pick and Enter
    in “Other…” go to the next unanswered one, wrapping, and Skip reads “Skip all”.
14. Each local chat writes its conversation, owner, tab number, title and mode, model and effort
    to the host's chat index (`core::chat_index`, `Home`) once it has a conversation and when its
    settings change. The kernel processes index saves and history reloads in order, then
    refreshes the lists that display saved conversations. A tab mounted without a chat makes one that opens the conversation the index places
    on that session, folder and number. `open_past` takes the conversation's saved settings.
15. Closing a chat tab leaves the chat registered under its owner; one with nothing in it
    closes. The Chats list's End, a deletion and archiving the session end it. An archived
    session's chat tabs stay and are built again on Resume, bound to their conversations.
    Overview, Working now and the Chats list show the active workspace's chats only; Needs you
    and notifications still reach every workspace.

## Gotchas

- The index's first read gives the chats made before homes were recorded the session of their
  folder (scratch folder or member worktree) and leaves a `.chat-homes` marker; unknown ones stay
  without a home.
- An active tab in any visible pane counts as on screen, including an unfocused pane. In Chat
  only, the displayed chat counts as on screen.
- Chat IDs and session-entry IDs stay stable for their lifetime on the host. A resume keeps the
  chat ID and adds a session entry. A mirror reuses its entities when those IDs recur.
- The client keeps remote composer drafts by machine, workspace and chat ID. Reconnect refreshes
  the feed without sending the draft. A retry of an unconfirmed submission can match its receipt.
- Detached holds the conversation while the CLI is open. The CLI uses its own interactive
  permission and project settings.
- If the provider rewrites the earlier transcript during the terminal session, close the chat
  and reopen it from Chats to load the updated history.
- A failed trust save reports the write error in the status bar and lets the user review the
  settings again.

## Tests

`crates/kernel/src/session/tests.rs` exercises the timer and the handoff's close and resume
ordering. `crates/kernel/src/session/tests/resilience.rs` covers failures, bounded restarts and conductor recovery.
`crates/app/tests/chat.rs` covers Restart, hibernation and terminal transcript additions.
`crates/app/tests/session_room.rs` checks first-prompt chat creation. `crates/app/tests/shell_overview.rs`
checks empty mission navigation, breadcrumbs and working and completed chats across workspace switches.
`crates/app/tests/sessions.rs` checks archive search, read-only transcripts, Clear preserving session
chats and Resume reopening the original conversation and reply.
`crates/app/tests/session_chats.rs` checks returning from Chat only to the room with a chat tab
already selected, a restored tab appearing once in the explorer before it is mounted, its
conversation and settings after opening, and closed and ended chats staying in the room. `crates/app/tests/dock.rs` closes a working
chat's pane without stopping it. The assembly test in `crates/app/tests/chat.rs` checks that adding the first repository
opens up the session Overview while keeping the same chat selected.
`crates/app/tests/chat.rs` also covers the worker card's scope and five-run estimate threshold,
a declined launch and a report in the conductor's inbox. Its card tests seed Manual mode or check the default Auto record.
`crates/kernel/src/session/tests.rs` compares the host and mirrored feeds for two worksets,
checks the full permission card, and verifies that a resume and reconnect keep the earlier
session entity. `crates/app/tests/chat.rs` opens a file link from the mirrored reply in the
host workspace, checks the permission card and closes its tab while the host still waits.
`crates/kernel/src/session/tests.rs` also exercises mission creation through loopback, reconnect
during a turn with attachments, competing approvals, stale restore previews and a checkout edit
between preview and confirmation. The mirrored chat UI test sends a prompt after reconnect and
checks that the composer clears when the host feed confirms it.
It checks reported quota windows in the composer at different widths and an account with no readings.
