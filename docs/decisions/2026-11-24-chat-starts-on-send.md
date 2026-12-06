# A chat starts its agent on the first message

2026-11-24, the owner. Replaces the chat that started its agent as soon as it showed
([2026-11-16-plans-accepted.md](2026-11-16-plans-accepted.md)).

- Opening a chat tab, changing settings, switching the provider or resetting a chat starts no
  agent process; the first sent message does. A failed start puts the message back in the
  composer.
- Pickers before the start read a self-refreshing cache: models and efforts, and slash commands
  for every provider. Each session's open updates it; a background probe fills it at launch when
  it is empty or the CLI's version changed, reading what the agent reports on open and sending no
  prompt.
- A past conversation opens with its history read from disk and no process; the first message
  resumes it.
- Before the start the account plan shows from the cache; limits show only from a live session.

Rejected: cached limits (a stale limit shown as a fact is worse than none); starting on the first
keystroke to hide the startup delay.
