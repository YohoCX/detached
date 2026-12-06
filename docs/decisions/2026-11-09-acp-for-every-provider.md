# Every agent provider goes through ACP, Claude included

Superseded by [2026-11-16-claude-direct-connection.md](2026-11-16-claude-direct-connection.md) and [2026-11-27-codex-app-server.md](2026-11-27-codex-app-server.md): one backend seam, Claude and Codex direct behind it, ACP for Antigravity.

2026-11-09, the owner: "I'd like one template for providers."

- Every provider runs as an ACP adapter behind one host contract; a new provider is a manifest,
  not a protocol.
- Why: one way to start, stop, configure and trust any agent.

Rejected: Claude on the Agent SDK sidecar and the rest on ACP, which the agent advised because ACP
lagged the SDK on usage, plan limits and `auto` mode.
