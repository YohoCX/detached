# Workspaces are the top-level context

Superseded in part by [2026-11-23-sessions.md](2026-11-23-sessions.md) and [2026-11-27-missions.md](2026-11-27-missions.md): chats belong to a session, not the workspace, and tabs split into panes instead of categories.

Superseded in part in 0.11.0 by [several windows](2026-12-22-several-windows.md): several workspaces at once are no longer rejected.

2026-11-18 and 2026-11-19, the owner.

- The workspace is the top-level context, one at a time in the window. A project can be attached
  to several workspaces.
- A project can be attached read-only, as a knowledge base (not built; docs/BACKLOG.md): kept
  fresh by fetch and pull, Detached's own writes refused in core, agents' `Edit`, `Write` and
  `NotebookEdit` denied on its paths, Council review-only. Bash, hooks and processes can still
  write there: it guards against a cooperative agent's accidents, not a deliberate escape, which
  is what Council's untrusted path is for.
- Third-party MCP servers are off in every chat and Council run; Detached's own server stays.
  Agents are extended through skills with scripts. Codex's servers are turned off by name, from
  the user's and the cwd's `config.toml`; one Codex learns elsewhere is a stated limit.
- Hooks load only from the user's own settings and repos the owner accepted.
- Start clean: per-project chats and runs were not migrated but archived, read-only. Deleting a
  workspace moves its chats and runs to the archive; Clear removes only what Detached made and
  can prove, never a transcript it did not start.
- Open in Zed is gone everywhere.
- Why: chats and runs tied to one repo did not match work across several repos. MCP servers run
  outside the sandbox and deny rules and cost context on every turn.

Rejected: several workspaces shown at once; migrating per-project chats and runs; read-only as a
UI-only state; read-only hardened against a deliberate escape (no writable home, denies on every
repo's git config and hooks), which broke ordinary builds and still left routes open; a Bash fence
for read-only projects, which broke ssh remotes; MCP servers off only beside a read-only project;
deleting a workspace's chats and runs with it; Codex off in chats and trusted runs.
