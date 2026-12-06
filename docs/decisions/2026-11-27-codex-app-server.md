# Codex on `codex app-server` directly, without the ACP adapter

2026-11-27, the owner. Replaces ACP as Codex's backend in
[2026-11-16-claude-direct-connection.md](2026-11-16-claude-direct-connection.md); ACP stays for
Antigravity and later providers.

- Codex gets a direct backend, `core::codex`, private like `core::claude`, on the user's own
  `codex app-server` behind `core::backend`, with `fake_codex` for the tests.
- codex-acp stays selectable as a fallback (Settings › Agents › Codex backend; Direct is the
  default) until the ported tests pass on every OS; its removal is its own commit.
- Why: codex-acp already runs `codex app-server`, so direct drops a hop, the adapter download and
  its build. The stable surface covers permissions, modes, cancel, resume, history and usage;
  background terminals and `requestUserInput` stay on the experimental API, as through the adapter.

Rejected: keeping Codex on codex-acp and fixing its debts there (they come from the extra hop);
`codex exec` one-shots ([missions](2026-11-27-missions.md)).
