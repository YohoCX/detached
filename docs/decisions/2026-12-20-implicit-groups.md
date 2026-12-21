# Agent message groups are implicit

2026-12-20.

- A worker sent from a session is in that session's group; the composer has no Join or New group
  item, and the room lists the session's workers.
- A finished worker, an archived or deleted session leave their group; an empty group is removed,
  on load too (`kernel::inbox::prune`), so `inbox.json` does not grow with dead groups.

Why: groups had to be joined by hand, and dead ones piled up in `inbox.json`.

Rejected: named groups joined from the composer, as before.
