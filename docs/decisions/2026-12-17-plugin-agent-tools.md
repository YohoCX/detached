# Plugin agent tools through detached-host

2026-12-17, decided with the owner.

- A plugin can declare an MCP stdio server (`[mcp] run = [...]`) and secrets (`[[secrets]]`). Its
  command follows the same install copy, consent prompt and folder-hash check as every other plugin
  command.
- Secret values live in Detached's encrypted secret store under the plugin's id, are edited as
  masked fields on Settings › Plugins, and reach only that plugin's MCP server environment.
- Core runs one shared stdio MCP server process per enabled plugin, started lazily on the first
  `tools/list` that needs it, restarted after a crash with backoff, and stopped when the plugin is
  turned off or Detached quits. Its stderr goes to a log file the plugin page can open.
- `detached-host` exposes each enabled plugin's tools in `tools/list` as `<plugin-id>__<tool>` and
  forwards `tools/call` results verbatim. Tools annotated with `readOnlyHint: true` run at once;
  all other plugin tools follow the confirmation rule (confirm unless Auto or Full), with a card
  naming the plugin, tool and arguments.
- Council participants, verifiers, untrusted sessions and plan-step workers receive no plugin tools.
  Workspace-scoped plugins apply only in that workspace's sessions.

Rejected: letting agent CLIs load MCP servers themselves. Sessions keep `--strict-mcp-config` on
purpose so only `detached-host` speaks to agents, giving every provider the same tools, secret
isolation and confirmations.
