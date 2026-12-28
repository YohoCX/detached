# The mode goes with the chat

2026-12-28, the owner, on a Codex chat in `Never asks` that Claude took over: it asked nothing while the box said
`On its own`.

- When another agent takes a chat over, its mode is kept, and it is shown as it is. `Never asks` stays `Never asks` with
  Claude and Antigravity too, though they do not offer it in their menus: the box, the menu and the check of a choice ask
  the agent that takes the next message.
- An agent that has no such mode takes the nearest stricter one, never a freer one, and the chat says so in one line.
  From the freest: `Never asks`, `On its own`, `Edits by itself`, `Plans first`, `Step by step`.
- In a repository that is not trusted nobody gets `Never asks` from another agent.
- One function decides it, `Provider::works_in`: for the handover, the defaults of new chats, and every start of a
  session, workers included.

Rejected: to begin the next agent in its own usual mode (the person has said how the work goes on); to refuse the handover.
