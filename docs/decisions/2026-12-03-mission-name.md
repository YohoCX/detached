# The conductor names its mission

2026-12-03, decided with the owner.

- A mission starts as "New mission" (`sessions::NEW_MISSION`). Once the goal is agreed in the
  interview, the conductor names it with the `name` act: a few words in the owner's language,
  like a task title. It does not ask.
- `name` works until the owner names the session: the agent may rename a mission it named itself,
  or one still named after its default or first prompt. After the owner renamed it,
  the act fails with "The owner named this session; keep its name.", so the agent never
  overrides the owner.
- The rename refreshes the session listing as the owner's Rename does, so the sidebar row, the
  title bar and the mission's chat tab follow.

Rejected: letting the agent rename at any time, which would fight the owner's own name.
