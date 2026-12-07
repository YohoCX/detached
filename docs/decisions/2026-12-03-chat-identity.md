# A chat belongs to its session; a tab only shows it

2026-12-03, a default taken for the autonomy work; confirmed by the owner 2026-12-07. Replaces
[2026-11-23-sessions.md](2026-11-23-sessions.md)'s ask before closing a chat with a turn in
progress.

- A chat has an owner: the session whose scratch folder or member worktree holds its folder,
  else the session current when it began. The host's chat index records it with the
  conversation, its tab number, title and last mode, model and effort. Chats from before the
  change get their session once from the folder; the others stay unassigned.
- Closing a chat tab closes the view and changes nothing in the agent's state: a turn in progress
  runs on, the chat stays registered under its owner and its agent hibernates only by the usual
  idle rule, so the tab closes without asking. A chat
  with nothing in it closes with its tab. Ending a chat is the Chats list's End, deleting it, or
  archiving its session.
- A restored tab, after a restart or a session's Resume, shows its conversation again and goes
  on with it on send, with its last settings. Archiving a session keeps its chat tabs, which
  come back on Resume.
- The session room and the explorer list a session's tabs, its chats without a tab and its past
  chats from the index.

Rejected: saving the conversation in the tab's layout; a conversation that starts after the
last layout save would be lost.
