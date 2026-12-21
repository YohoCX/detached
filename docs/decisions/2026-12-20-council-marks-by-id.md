# Council's workspace trust marks keyed by workspace id

2026-12-20.

- A workspace's trust mark (own remote, forks) is stored under the workspace id, so a rename keeps
  it. Marks saved under a name migrate to the id on load (`council::marks::migrate_workspaces`).

Why: names change; a renamed workspace silently lost its trust.

Rejected: keys by workspace name, as before.
