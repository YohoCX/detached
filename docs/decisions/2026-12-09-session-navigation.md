# Session navigation and worker history

Decision for Desktop 0.9.0, recorded 2026-12-09.

The session rail is where the owner finds a conversation. A session with many workers used to
push the owner's other chats out of view. Repeating a full-width New chat row under each open
session made the list longer even when those sessions were idle.

- Put one compact New chat action on the session row. It creates the conversation in that
  session and focuses the composer. Keep the action reachable by keyboard.
- Keep ordinary chats and conductors in the rail. Open **Workers** from the chat header.
  Every conductor in a session sees the same workers. Group them under **In progress**,
  **Paused** and **Completed**. Show the question or reason for a pause when known. Collapse
  completed work initially and preserve the distinction between success, failure and cancellation.
- A worker row opens its conversation or saved report. Returning focus, reopening the session
  and reconnecting to a host preserve access to that session's history.
- Open older conversations from the session's history. After archiving or deleting one,
  keep the history open at the same session and filter so the owner can manage the next chat.
  Deleting a conversation and removing its worktree are separate choices.

This preserves [chat ownership](2026-12-03-chat-identity.md) and the owner's
[choice of rail width](2026-12-03-rail-manual.md).
