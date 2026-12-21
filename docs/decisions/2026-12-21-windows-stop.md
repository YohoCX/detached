# Windows Stop leaves mid-session command cleanup to the CLI

2026-12-21.

- On native Windows, Stop (`interrupt`) and background-task stop (`stop_task`) are forwarded to
  the CLI alone; Detached does not terminate individual processes inside the CLI's Job Object while
  the session stays open.
- No command outlives its session: every CLI runs in its own Windows Job Object with
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` (`core::proc::job::Job`), and `Proc` terminates the job and
  waits for it to drain when the session closes or Detached exits.

Why: every process the CLI starts—MCP servers, live background tasks, foreground tool shells and
their grandchildren—shares that one Job Object, and none of the provider wire protocols (Claude
`stream-json`, Codex, ACP) reports OS PIDs for tool calls or background tasks. When the CLI ends a
command on Windows it terminates the command's shell alone because Windows has no POSIX process
group kill for windowless piped children, leaving grandchildren orphaned in the shared job. From
outside the CLI, Detached cannot tell those orphans apart from unrelated processes in the same job.

Rejected:
- Sweeping unrooted processes in the job on Stop: kills live detached helpers, daemons, or
  background-task workers whose launcher exited earlier.
- Diffing rooted processes before and after Stop: still kills any unrelated background task or MCP
  helper whose launcher exits during the stop window, and misses commands whose shell has not
  exited yet (or persistent shells) because they stay rooted under the CLI alongside live tasks.
- Matching process command lines against tool inputs: grandchildren (`perl`, `python`, `node`,
  `cargo`) rarely match the shell command text, and identical commands running in parallel cannot be
  told apart.

Only the CLI that spawns each command can isolate it cleanly on Windows, by placing each command in
its own nested Job Object (Windows 8+).
