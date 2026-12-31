# Post-turn limits, command output cadence and Windows shims

2026-12-29

## Only the opening limits read disables Codex limits

A slow Codex rate-limit check after a turn stalled the next message for five seconds and, when it timed out or
failed, hid rate limits for the rest of the chat.

- `Request::Limits` now records whether the read is the opening probe (`opening: bool`) alongside the pending turn end.
- Only the opening read blocks queued prompts before inference and turns limits off on failure (`Update::Lacks`).
- A post-turn read blocks only until its two-second wait ends the turn. Once the turn has ended, a late reply updates
  limits with `before_turn: false`, a late failure or timeout drops that sample without blocking anything, and the next
  turn asks again.
- Rejected: giving up on limits after any late post-turn read (a temporary slowdown loses figures for the whole chat);
  or waiting out the full five-second timeout before ending the turn (slows every turn when the server is sluggish).
- Rule: `Live::tick`, `Live::dispatch` and `Live::answered` in `crates/core/src/codex/session.rs` and `frames.rs`.
- Test: `a_turn_ends_without_waiting_out_the_limits_read` in `crates/core/src/codex/tests.rs`.

## Running command output coalesces to one update per 50 ms beat

A command that prints many small chunks cloned and sent its whole accumulated output on every delta, making chats
sluggish over a remote link.

- One shared state machine, `OutputBeat` (`OUTPUT_BEAT = 50 ms`), governs both Codex and ACP.
- The first output piece of a running tool goes out at once so feedback starts immediately. Further deltas within the
  beat append in place and wait; one update sends when the beat elapses.
- When a command finishes, changes status, or the turn ends, any buffered tail is flushed immediately so the last state
  is always complete.
- Rejected: buffering the first piece too (adds visible lag to short commands); writing separate timers and rules in
  Codex and ACP (lets the two backends drift); or changing the wire protocol to delta-only updates (would break older
  clients).
- Rule: `OutputBeat` in `crates/core/src/backend/output_beat.rs`, used by `Live` in
  `crates/core/src/codex/session.rs` and `Demux` in `crates/acp/src/session.rs`.
- Tests: `OutputBeat` unit tests, `rapid_command_output_deltas_coalesce_and_complete_with_full_output` in
  `crates/core/src/codex/tests.rs`, and `acp_output_deltas_coalesce_per_beat_and_flush_on_completion_or_turn_end` in
  `crates/acp/src/tests.rs`.

To look at: `Demux::schedule_flush` spawns a short-lived timer thread only while buffered ACP deltas wait for a beat.
Verify under heavy concurrent ACP sessions that no thread outlives its adapter after drop.

## Windows PATH checks PATHEXT and resolves agent shims before launch

On Windows, agent CLIs and plugin tools installed via npm expose `.cmd` shims on `PATH`. Because `env::which` looked
only for `.exe`, Detached reported them as missing; yet launching a `.cmd` shim directly fails when arguments contain
line breaks (such as system prompt additions).

- On Windows, `env::which` tries `.exe` across every absolute `PATH` folder first so a native binary always wins, then
  tries the runnable `PATHEXT` endings (`.cmd`, `.bat`, `.com`) in `PATHEXT` order (ignoring non-runnable entries such
  as `.js` or `.vbs`).
- For auto-discovered `.cmd`/`.bat` agent shims, `resolve_shim` reads the shim text (finding an `.exe` or `node` with a
  `.js`/`.mjs`/`.cjs` script, falling back to `package.json` `bin` under sibling `node_modules`) and launches that
  program directly with the arguments, bypassing `cmd.exe`.
- If an auto-discovered shim cannot be resolved, Detached never executes it: `CliInfo` marks `unreadable_shim`
  (`#[serde(default)]` for wire compatibility), `Hindrance::NeedsPath` reports `Installed, enter its path`, Installed
  agents hides Install and Log in and asks for the program path in Details, and the chat banner offers Set up.
- An explicitly typed path in Settings still resolves readable shims, and falls back to running the given path directly
  so custom wrapper scripts keep working when arguments have no line breaks.
- Rejected: keeping agents `.exe`-only on Windows (leaves npm-installed agents unseen); spawning `.cmd` through
  `cmd.exe` (breaks on multiline arguments and risks shell metacharacter parsing).
- Rule: `which_windows` in `crates/core/src/env.rs`, `parse_cmd_shim` / `resolve_shim` in
  `crates/core/src/adapters/cli/shim.rs`, `resolve_cli` / `installed_command` in `crates/core/src/adapters/cli.rs`, and
  `Hindrance::NeedsPath` in `crates/kernel/src/agents/readiness.rs`.
- Tests: `which_tests` in `crates/core/src/env.rs`, `shim::tests` in `crates/core/src/adapters/cli/shim.rs`,
  `resolve_cli_resolves_configured_cmd_shims_and_keeps_custom_cmd_runnable` in `crates/core/src/adapters/cli.rs`,
  `hindrance_and_verdict_cover_every_readiness_state_including_catalog_blocked_codex` in
  `crates/kernel/src/agents/tests.rs`, and
  `an_unreadable_shim_says_the_agent_is_installed_and_asks_for_its_path` in `crates/app/tests/person/agents.rs`.

To look at: the optional Codex ACP adapter passes the CLI through a single `CODEX_PATH` environment variable, which
cannot carry `node.exe` plus a `.js` script; when Codex runs through that opt-in adapter with a Node `.cmd` shim, the
shim path is still passed in `CODEX_PATH` (direct Codex launches `node.exe` and the script directly).

To look at: plugin commands resolved via `env::which` on Windows now find `.cmd` tools such as `npx.cmd` on `PATH` and
spawn them directly; a plugin command that passes multiline arguments to a `.cmd` on Windows would still be refused by
`std::process::Command`.
