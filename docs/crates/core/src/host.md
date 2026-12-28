---
checked: 2026-12-17
covers:
  - crates/core/src/host.rs
  - crates/core/src/host/http.rs
---
# core::host

## Purpose
The host's tools as an MCP server: `detached_read`, `detached_act`, plugin MCP tools
(`<prefix>__<tool>`), and the `detached_tool` broker. It turns one JSON-RPC message into its
response and hands each parsed `detached_read`/`detached_act` call to a callback (and plugin tool
calls to `PluginHost`); transport, scope and the answers belong to the caller. The kernel builds
one per session (`crates/kernel/src/session.rs`).
`core::claude` serves it to the CLI as an SDK MCP server over its control channel; direct Codex and
ACP serve it through `host::http`, Streamable HTTP on 127.0.0.1 with a secret path per session.

## Public API
- `READ`, `ACT`, `TOOL` (`"detached_tool"`), `DIRECT_TOOL_BUDGET` (`12`) — the host tool names and
  direct plugin-tool cap; `Call` — `Read(query)` or `Act(Act)` (plugin MCP calls go through
  `PluginHost::call`).
- `PluginTool` — metadata for a plugin MCP tool: `{ plugin, prefix, exposure, tool: plugins::mcp::ToolInfo }`
  (`ToolInfo` carries `name`, `description`, `input_schema`, `read_only`, `always_confirm`).
- `PluginHost` — trait (`list`, `list_cached`, `call(prefix, tool, arguments)`) bridging enabled
  plugin MCP servers into `detached-host`.
- `Act` — every action, serde-tagged `{"action": "<snake_case>", "args": {...}}`: the Council reports
  (`report_*`, `done`), `proc`, `define`, `gate`, `send`, `watch`, `council`, `assemble`, `work`,
  `report_step`, `track`, `name`, `finish_session`, `title`, `tracker`, `jira`, `forge`. `Act::name()` is what `Identity::may` checks.
  `Act::Gone` reads what older conversations and hosts still send (`loop`, `resume_loop`, `stop_loop`, `mission`); it is
  offered to nobody and refused with words that name `track`.
- `Outcome::check`, `Synthesis::check`, `Rank::check` refuse blank arguments (and a rank outside 1–5).
- `CouncilAct` carries the caller's `intent` and `focus` (required in the schema; `council::run::start_of`
  refuses a call without them), `criteria`, `paths`, `depth` (standard when left out) and `lenses`.
- `ProcAct`, `DefineAct`, `GateAct`, `SendAct`, `WatchAct`, `CouncilAct`, `AssembleAct`, `WorkAct`,
  `NameAct`, `FinishSessionAct` (force, goal, result, checks, remaining; also read as `finish`), `TitleAct`, `TrackerAct` / `JiraAct` (`op`: `transition`, `comment`, `assign`, `create`), `ForgeAct` (`ForgeOp`) — typed args; all typed acts refuse unknown fields by name. `repo` is optional on `proc`, `define`, `gate`, `watch`,
  `council`, `forge` and `work` (defaults to the session's sole repo in single-repo chats).
- `Role` — `Chat`, which gets `tracker` / `jira` and `forge` and may `title` its own chat at any time (no Council reports or `assemble`); `Session` (any chat of a named session) adds `assemble`, `answer`, `work`, `finish_session`;
  `Mission` (the session's own chat) adds `assemble`, `answer`, `finish_session`, `track`, `name` and the conductor's guidance and playbooks; `Worker` omits `council`, `assemble`, `tracker`, `jira` and `forge`; `Draft` is read-only with no actions or plugins.
- `Role::Step` — a task's worker: `detached_act` alone, with `proc`, `report_step` and `ask_lead`.
- `Role::Participant` — a Council participant or untrusted role: `detached_read` and report actions alone (never `tracker`, `jira` or `forge`).
- `server(answer)` = `server_as(Role::Chat, answer)` → `backend::Tools`; `server_with(role,
  plugins, answer)` and `server_for(role, can, plugins, answer)` filter advertised actions by `can`
  and take `Option<Arc<dyn PluginHost>>` to add dynamic plugin MCP tools and `detached_tool`
  (for all roles except `Role::Participant` and `Role::Draft`); `answer(Call)` returns the result
  or an error string the agent sees.
- `http::Route::new(tools, breach)` — a private loopback URL; dropping it revokes the path,
  `breached()` says whether a second client took it.

## Flow
1. `initialize` echoes the client's `protocolVersion`, declares `tools` (and `prompts` for
   non-step roles), names `detached-host`.
2. `tools/list` returns the role's tools with hand-written schemas and descriptions (`detached_read`
   instructs agents to check skills for the task at hand), plus up to `DIRECT_TOOL_BUDGET` (12)
   `Exposure::Direct` plugin MCP tools as `<prefix>__<tool>` and `detached_tool` whenever overflow
   or `Exposure::Search` tools exist.
3. `prompts/list` and `prompts/get` (non-step roles) expose active skills by dispatching
   `Call::Read` queries against `skills` / `skills(name:)` so all providers see them over the
   existing MCP channel.
4. `tools/call`: `detached_read` takes `arguments.query` as a string; `detached_act` deserializes
   `arguments` into `Act` (`WorkAct` on `work` carries optional `plugins: [ids]`);
   `detached_tool` handles `{op: "search", query, plugin?}` (top 8 cached definitions, no spawn)
   and `{op: "call", tool, arguments}` (same dispatch/confirmation path as direct plugin tools);
   direct `<prefix>__<tool>` names dispatch to the plugin's MCP server; any other name is an error.
5. A step server refuses everything but `proc`, `report_step` and `ask_lead` before `answer` runs.
6. `answer`'s string result goes back as is, other JSON serialized; any `Err` (parse or
   `answer`'s) becomes the text with `isError: true`.
7. A notification (no `id`) gets an empty result; `ping` gets `{}`; an unknown method with an `id`
   gets JSON-RPC error `-32601`.
8. Over HTTP the path's first `initialize` binds it to the `Mcp-Session-Id` it returns; a second
   `initialize` removes the path and runs `breach`.

## Gotchas
- Tool errors are never JSON-RPC errors: they are a normal result with `isError: true`, so the
  agent reads them.
- `answer` runs on the backend's thread (an HTTP connection's for Codex and ACP) and blocks it; the
  kernel's callback ships the call to the main thread and waits on a channel.
- Descriptions and `inputSchema` in `tools()` are written by hand: keep them in line with `Act`'s
  serde shape, the kernel's SDL (`crates/kernel/src/host/schema.graphql`) and the cookbook playbook.
- `detached_act`'s description tells the agent that in Auto or Full mode confirmable actions run
  at once ([decision](../../../decisions/2026-12-03-agents-in-auto-mode.md)).
- `http` refuses any request with an `Origin` header or a `Host` other than `127.0.0.1:<port>`
  (DNS rebinding), non-POST requests, and bodies over 8 MB or chunked.
- Permissions, the active task and the kernel's checks (`proc` only where `agents = start`,
  `define` refused on processes its owner set Off or Read) live in the kernel, not here; see
  [kernel::proc](../../kernel/src/proc.md), [worker dispatch](../../kernel/src/session/work.md),
  [task list](../../kernel/src/session/plan.md).

## Tests
- `crates/core/src/host.rs`: `answers_the_handshake_lists_two_tools_and_dispatches_their_calls`,
  `assemble_lists_its_schema_and_passes_the_requested_branch_overrides`,
  `a_mission_s_read_tool_advertises_the_playbooks`, `the_gate_action_takes_only_the_checkout_path`,
  `work_is_advertised_to_session_chats_and_requires_a_checkout_and_brief`,
  `define_lists_its_schema_and_refuses_unknown_fields`, `track_and_name_are_advertised_to_missions_alone`,
  `the_cookbook_s_actions_exist_with_their_required_args`,
  `only_the_step_worker_lists_the_typed_step_report`, `a_council_act_names_its_subject`,
  `an_outcome_argues_all_six_answers`, `a_rank_without_a_reason_is_refused`,
  `broker_enforces_direct_budget_searches_cached_and_dispatches_calls`,
  `work_and_loop_accept_optional_plugins`,
  `step_role_exposes_scoped_plugin_tools_and_keeps_step_restrictions`.
- Transport: `the_host_tools_answer_on_the_session_s_own_pipes_with_nothing_in_argv`
  (`crates/core/src/claude/tests.rs`); HTTP by `crates/acp/src/tests.rs`'s
  `the_host_tools_answer_the_client_that_initialized_first_and_no_other`.
- Run: `cargo test -p detached-core host::`.
