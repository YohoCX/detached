# Codex on `codex app-server` directly, without the ACP adapter

2026-11-27, the owner. Plan: [PLAN-0.8.0.md](../../PLAN-0.8.0.md), task M14. Supersedes the "ACP stays the backend
of Codex" line of [2026-11-16](2026-11-16-claude-direct-connection.md); ACP stays for Antigravity (`agy acp`) and
later providers.

## Decided

- **Codex gets a direct backend**, `core::codex`, private like `core::claude`, on the user's own `codex app-server`
  behind `core::backend`, with `fake_codex`, the scripted CLI the tests run.
- **Why:** codex-acp 2.6.0 already runs `codex app-server` with `experimentalApi`, so direct drops a hop, the
  adapter download and its bun build. The stable surface covers permissions, modes, cancel, resume, history and
  usage; background terminals and `requestUserInput` stay on the experimental API, as today through the adapter.
- **The order:** one session end to end first, then the codex-acp tests ported; codex-acp stays selectable until
  they pass on every OS, and its removal (the adapter catalog for Codex) is its own commit.

## Rejected

- **Keep Codex on codex-acp** and fix its TECHDEBT rows in the adapter path: the rows come from the extra hop.
- **`codex exec` one-shots:** see [missions](2026-11-27-missions.md).
