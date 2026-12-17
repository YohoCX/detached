# Plugin agent tools through detached-host

2026-12-17, decided with the owner.

- A `detached = 2` plugin can declare an MCP stdio server (`[mcp] run = [...]`, optional `prefix`,
  `tools` allowlist and `always_confirm`) and secrets (`[[secrets]]`, with optional `default`).
  Its command follows the same install copy, consent prompt and folder-hash check as every other
  plugin command, runs in the plugin folder with `{plugin_dir}` expanded in argv, and must pin
  `uvx` (`==<version>`) and `npx` (`@<version>`) packages.
- Secret values live in Detached's encrypted secret store under `plugin:global:<id>` /
  `plugin:ws:<workspace>:<id>` (never in `envProfiles`), are deleted on plugin removal, are edited
  as masked fields on Settings › Plugins, reach only that `(scope, id)` MCP server, and are
  redacted in its stderr log.
- Core runs one stdio MCP server process per `(scope, plugin id)`, caches `tools/list` on disk
  under the cache directory keyed by scope, id and plugin hash after Test or first start so
  opening a chat does not spawn every enabled server, starts the server on first call, restarts
  after a crash with backoff, and stops it when turned off or Detached quits.
- `detached-host` exposes up to 12 tools from `exposure = "direct"` (default) plugins directly as
  `<prefix>__<tool>` (capped at 36 characters; optional `[mcp] prefix` up to 16 characters replaces
  the plugin id). Overflow tools and every tool of `exposure = "search"` plugins sit behind one
  host tool `detached_tool` (present only when at least one tool sits behind it):
  `{op: "search", query, plugin?}` returns up to 8 cached definitions without spawning, and
  `{op: "call", tool, arguments}` runs through the same dispatch and confirmation path as a direct
  call. Tools with `readOnlyHint: true` run at once; `[mcp] always_confirm` and
  `destructiveHint: true` tools wait for the user in every mode; all other tools confirm unless
  Auto or Full, with a card naming the plugin, tool and arguments.
- Each chat/mission conversation can toggle enabled MCP plugins in its composer (persisted with its
  session entry), and `work` / `loop` in `detached_act` accept optional `plugins: [ids]` (defaulting
  to the parent session's selection). Council participants, verifiers and untrusted sessions
  receive no plugin tools. Workspace-scoped plugins apply only in that workspace's sessions.

Rejected: letting agent CLIs load MCP servers themselves. Sessions keep `--strict-mcp-config` on
purpose so only `detached-host` speaks to agents, giving every provider the same tools, secret
isolation and confirmations.
