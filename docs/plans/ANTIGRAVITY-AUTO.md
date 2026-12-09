---
covers:
  - crates/acp/src/lib.rs
  - crates/core/src/host.rs
---
# Antigravity in Auto mode

**Status (2026-12-09).** Open, nothing changed yet. Seen on agy 1.5.23 with Gemini 4 Neon, High,
Permissions Auto, in a mission conductor.

## What the owner saw

- Each `detached_act` call showed an "Antigravity asks to use Run" card (MCP Tool
  `detached_act`, `ServerName: detached-host-<8>`, `ToolName: detached_act`), answered
  "allowed", not "allowed automatically". The "Default" under the title is the workspace name,
  not the mode.
- The calls arrived as `{"action": "work", "args": [null]}` and failed. The turn stopped after
  2 min.

## Findings

- The mode reaches agy: `~/.gemini/antigravity-cli/log/acp-server-*.log` has
  `Session … mode set to auto`.
- agy has two separate settings: the execution mode (default, accept-edits, auto, plan) and
  `toolPermission` (`request-review` by default, `always-proceed`, `strict`,
  `proceed-in-sandbox`). Auto classifies edits and terminal commands. According to agy's
  changelog, only `always-proceed` approves MCP calls without asking.
- Detached allows its own host tools' asks itself (`crates/acp/src/lib.rs`, `host()`), and for
  Antigravity matches the call name `mcp_<server>_…` (`HostToolMatch::NamePrefix`). agy 1.5.23
  apparently asks with a generic Run / `call_mcp_tool` that carries `ServerName` and `ToolName` in
  its input, so the match fails and the ask reaches the owner. This comes from the card, not a
  captured payload.
- The server name is random per open (`detached-host-<random8>` in `crates/acp/src/lib.rs` and
  `crates/core/src/codex.rs`), so an "allow always" given in agy is lost on the next start.
- Two other asks came from the agent's own shell commands with `BypassSandbox: true`. Those are
  agy's to ask.

## Steps

1. Capture the real `session/request_permission` payload agy sends for a host tool call. Match our
   server by its `ServerName` (or whatever field carries it) as well as by the name prefix. Add a
   case to `crates/acp/src/tests.rs` and `fake_acp`.
2. Find why `args` arrives as `[null]`. Suspect: `detached_act`'s `args` is an `anyOf` of many
   objects, which Gemini does not fill. Options: a flat object with optional fields, or one tool
   per action. Check on a real `agy`.
3. Decide whether the server name still needs its random suffix once step 1 works.
4. Optional: tell agents in `detached_read`'s description to batch their reads into one query, as
   the cookbook does.
