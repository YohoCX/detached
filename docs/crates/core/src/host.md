---
covers:
  - crates/core/src/host.rs
  - crates/core/src/host/http.rs
---
# core::host

## Purpose
The host's tools as an MCP server: `detached_read` and `detached_act`. It turns one JSON-RPC
message into its response and hands each tool call, parsed, to a callback; transport, scope and
the answers themselves belong to the caller. The kernel builds one per session
(`crates/kernel/src/session.rs:264`). `core::claude` serves it to the CLI as an SDK MCP server
(`crates/core/src/claude.rs:315`). Direct Codex and ACP use `host::http` to serve it over
Streamable HTTP on 127.0.0.1 with a secret path per session.

## Public API
- `READ`, `ACT` — the tool names, `"detached_read"` and `"detached_act"`.
- `Call` — a parsed tool call: `Read(query)` or `Act(Act)`.
- `Act` — `ReportFinding(Finding)`, `ReportVerdict(Verdict)`, `ReportGroup(Group)`,
  `ReportOutcome(Outcome)`, `ReportSynthesis(Synthesis)`, `ReportIdea(Idea)`, `ReportRank(Rank)`,
  `Done(Done)`, `Proc(ProcAct)`, `Define(DefineAct)`, `Gate(GateAct)`, `Send(SendAct)`, `Watch(WatchAct)`,
  `Council(CouncilAct)`, `Assemble(AssembleAct)`, `Work(WorkAct)`,
  `Loop(Plan)`, `ResumeLoop(ResumeLoop)`, `ReportStep(StepReport)`,
  serde-tagged as `{"action": "<snake_case>", "args": {...}}` (`crates/core/src/host.rs:23`).
- `Act::name()` — the action's snake_case name, such as `"report_rank"`; what `Identity::may`
  checks, with `Outcome::check`, `Synthesis::check` and `Rank::check` refusing blank arguments.
- `Outcome` — a triage's six answers, each argued, and the one recommended; `Synthesis` — a
  dialectic's recommendation and why; `Idea` — a brainstorm's title and body; `Rank` — an idea's
  id, value and cost from 1 to 5, and the reason, which may not be blank.
- `Finding` — severity, class, title, body, optional fix, file, line, optional end line, quote,
  lenses.
- `Severity` (`critical`, `major`, `minor`), `Class` (`correctness` … `tests`).
- `Verdict` — the finding's id, a `Judged` verdict, quote, optional body, and `same_as`: the
  `ref` of the earlier finding its brief shows that it is the same issue as.
- `Judged` — `confirmed`, `refined`, `rejected`, `immaterial`, `pre_existing`.
- `Done` — `nothing_found`, optional note.
- `ProcAct` — `op` (`Op`: `start`, `stop`, `restart`), the repo's path and the process's name; the
  kernel runs it only where the definition's `agents` is `start` (`crates/core/src/host.rs:223`).
- `DefineAct` — `repo`, `name`, `command`, optional `folder`, `ready` (a regex) and `profile`,
  unknown fields refused and left-out ones not serialized. The kernel saves it as the repo's
  defined process with `agents = start`; it refuses one its owner set to Off or Read
  ([kernel::proc](../../kernel/src/proc.md)).
- `GateAct` — `repo` takes the checkout's path. The kernel returns the exit result, diagnostic
  summary and log references.
- `SendAct` — `to` (a session's id), `text`, optional `reply_to` (a message's id); the kernel
  delivers it only within the sender's group (`kernel::inbox::send`).
- `WatchAct` — the repo's path and `process` (a running one's name) or `pipeline` (an id; the
  branch's newest when neither is given); one message comes back through the inbox.
- `AssembleAct` — `repos` entries carry the main checkout's `repo` path and optional `branch`
  and `base` overrides. The shared `branch` defaults to the named session's branch once set.
  An optional `scope` appears in the confirmation. With `repos: []`, the tool lists the owning
  workspace's repository names and paths.
- `WorkAct` — `repo` takes the absolute path of a session worktree and `brief` holds the
  worker's instructions. An optional `scope` carries `items`, `files`, `repos`,
  `owner_decisions` and `fits_context`. Dispatch returns the conversation ID in `worker`
  and the historical `estimate` when scope is supplied. See [worker dispatch](../../kernel/src/session/work.md).
- `server(answer) -> backend::Tools` — the server; `answer(Call)` returns the result or an error
  string the agent sees (`crates/core/src/host.rs:300`).
- `server_as(role, answer)` — `Role::Chat` is `server`'s; `Role::Session` (any chat of a named
  session) adds `work`, `loop` and `resume_loop`; `Role::Mission` (the session's own chat) adds
  `track`, `name` and the conductor's guidance and playbooks; `Role::Step` exposes `detached_act`
  with `proc` and `report_step` alone. `track` takes a `sessions::tasks::Edit` and returns the
  session's task list; an empty one only reads it; `name` names a mission still called "New mission".
  [Plan loop](../../kernel/src/session/plan_loop.md)
- `http::Route::new(tools, breach)` opens a private loopback path. Dropping the route revokes it.

## Flow
1. `initialize` echoes the client's `protocolVersion`, declares `tools`, names `detached-host`.
2. `tools/list` returns the caller's tools with their JSON schemas and descriptions.
3. `tools/call`: `detached_read` takes `arguments.query` as a string; `detached_act` deserializes
   `arguments` into `Act`; any other name is an error.
4. The parsed `Call` goes to `answer`. A string result is the text as is; other JSON is
   serialized; an `Err` (parse or `answer`'s) becomes the text with `isError: true`.
5. A notification (no `id`) gets an empty result; `ping` gets `{}`; an unknown method with an
   `id` gets JSON-RPC error `-32601`.

## Gotchas
- `detached_read` advertises `inboxPage` for large queues and reports. Agents can find the cursor recipe in `{ playbook(name: "cookbook") }`.
- `detached_act`'s description tells the agent that in Auto or Full mode the actions the user
  would confirm run at once, so it should use them on its own
  ([decision](../../../decisions/2026-12-03-agents-in-auto-mode.md)).
- Tool errors are never JSON-RPC errors: they come back as a normal result with `isError: true`,
  so the agent reads them.
- `answer` is called on the backend's thread (the HTTP connection's for direct Codex and ACP) and blocks it; the
  kernel's callback ships the call to the main thread and waits on a channel.
- The tool descriptions and `inputSchema` in `tools()` are written by hand: keep them in line with
  `Act`'s serde shape and the kernel's SDL (`crates/kernel/src/host/schema.graphql`).
- The `args` schema is an `anyOf`. Serde ties `args` to `action` during deserialization.
- Notifications are answered with a result object anyway; the transport decides whether to send it.
- The step server refuses calls outside its two actions before dispatch. The kernel dispatch
  checks permissions and the active step. `assemble` takes its workspace and session ids from
  the chat's host tools.

## Tests
- `crates/core/src/host.rs` unit test
  `answers_the_handshake_lists_two_tools_and_dispatches_their_calls`: initialize, a notification,
  `tools/list` names, read success and refusal, an act's text, a malformed `done`, an unknown
  method's `-32601`, and that `report_finding` parses.
- `assemble_lists_its_schema_and_passes_the_requested_branch_overrides` checks tool discovery
  and the typed round trip for shared branch, worktree branch and base.
- `a_mission_s_read_tool_advertises_the_playbooks` checks that discovery advertises playbooks to
  a conductor.
- `the_gate_action_takes_only_the_checkout_path` checks discovery and rejects command overrides.
- `work_is_advertised_to_session_chats_and_requires_a_checkout_and_brief` covers discovery per
  role, dispatch shape, typed scope and malformed arguments (`crates/core/src/host.rs`).
- `define_lists_its_schema_and_refuses_unknown_fields` checks `define`'s required args and that
  it cannot carry `agents`.
- `the_cookbook_s_actions_exist_with_their_required_args` checks each action in the cookbook.
- `only_the_step_worker_lists_the_typed_step_report` covers step discovery, report validation
  and refusal of other tools and actions.
- Run: `cargo test -p detached-core host::`. How `Tools` reach the CLI is tested with a stub, not
  this server: `the_host_tools_answer_on_the_session_s_own_pipes_with_nothing_in_argv`
  (`crates/core/src/claude/tests.rs:168`); over HTTP by `crates/acp`'s
  `the_host_tools_answer_the_client_that_initialized_first_and_no_other` and the tests after it.
