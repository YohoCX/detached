# Agents of any mission, workspace and machine find each other

Decided 2026-12-22 by the owner; not built yet ([backlog](../BACKLOG.md)).

- A mission has an address, `name@machine`, over ids that a rename does not change.
- It carries tags by itself: machine, workspace, repositories, branch, issue, role, state; and feature tags anyone can set.
- The owner points missions at each other with `@` in the chat, a shared feature tag or a link; agents also search by
  themselves.
- They see each other's goal, state, tasks and changed files, and the chat on request. A workspace can be closed to
  others; open is the default.
- A conversation is one line `Asked …` in both chats, which opens. A page Agents shows all that works on all machines, by
  tags.
- A message from an agent is marked as one and is a request, not the owner's order.
- Messages of others wake a mission at most five times in a row without a turn of the owner or a finished task, so a ring of
  missions stops as well. An edited file does not reset the count.

Why: missions work on the same feature in several repositories and machines and know nothing of each other.

Rejected: a common channel for all agents (noise, and every message costs tokens to everyone); links by hand alone.
