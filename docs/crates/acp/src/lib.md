---
checked: 2026-12-11
covers:
  - crates/acp/src/lib.rs
  - crates/acp/src/testutil.rs
---
# detached_acp

## Purpose
The ACP client behind [core::backend](../../core/src/backend.md): Antigravity on the user's
`agy acp` (`Launch::AcpCli`), and Codex on the `codex-acp` adapter from the signed catalog when
`adapters::Config::codex_acp` is on. A blocking API; the async protocol crate stays inside. The
kernel takes it through `backend()` when `adapters::Config::backend` says `Acp`; `crates/app` does
not depend on it. Why: docs/decisions/2026-11-25-antigravity-acp.md,
2026-11-16-claude-direct-connection.md. Antigravity's history: [history](history.md).

## Public API
- `backend()`: the process-wide ACP backend: open, resume, past, archive_past, transcript,
  delete. Default `caps()`: no limits, no `stop_task`, no blocked paths.
- `testutil` (feature `testutil`): `fake()` builds `fake_acp` once; `install(core, version)`
  installs it as Codex's adapter and turns `codex_acp` on; `install_as` installs any program.

## Flow
1. `adapter` finds the CLI and checks its version: an adapter against its catalog entry, an
   ACP CLI against its own floor. Old refuses; blocked warns a chat and refuses the rest
   (`lib.rs:259`).
2. `Full` on a provider with a full flag adds the flag to argv, only for a verifier or a trusted
   chat (`wants_full_flag`).
3. Codex: an untrusted participant gets a `CODEX_HOME` of its own; otherwise `CODEX_CONFIG`
   turns off each MCP server of the user's and the project's config by name (`mcp_off`).
4. Trusted local chats get private adapters with per-run scratch. A session with a deadline or
   exit guard also gets a private adapter. Other sessions share by executable, args and env.
5. `Adapter::start` spawns it, runs the connection on thread `acp-<pid>` and sends `initialize`
   within the caller's deadline or 60 s (a shared start that fails frees its slot), keeping the
   version, prompt capabilities and system-prompt support (including Antigravity's
   `_meta.antigravity.systemPrompt.append`).
6. `Acp::start` refuses an untrusted chat for a provider with `RepoTrust::RequireTrust`, opens the
   host tools' loopback route as `detached-host-<random>`, then `session/new` or `session/load`
   with that server, the extra dirs, the system prompt when supported, and for Antigravity
   `_meta.antigravity` (`eagerMcpServers` for the host server, and `systemPrompt.append` when
   advertised). Trusted local chats get the scratch guidance in that prompt.
7. `configure` sets mode, model and effort from `config_of`; a refused one fails the open and
   closes the session, but for an effort, and with `validate_choices` a model, which stays at the default.
8. `Demux` routes the adapter's events to each session's sink; events before the open's answer
   (a load's replay) wait in `early` (`lib.rs:596`).
9. Prompts and setting changes queue per session; `dispatch` sends one change at a time and a
   prompt only once the changes ahead of it are answered, with their model and effort.
10. A permission request fills in title, kind and input from the call's earlier updates. A host
    tool call is allowed unasked by the provider's `HostToolMatch` (for Antigravity, either
    `mcp_<server>_` or `call_mcp_tool` with `rawInput.ServerName == server`); others become ask
    cards answered `allow_once` or `reject_once`, never an `_always`.
11. Cancel drops a queued prompt (ending it `Cancelled`) or sends `session/cancel`; a turn still
    running 30 s later ends the session with a failed turn. A setting unanswered for 30 s is
    refused and the queue goes on. `call` always has a bound: 60 s to open, 30 s otherwise;
    prompts have none.
12. Dropping a session sends `session/close`; `Closed` follows. The last session gone drops the
    adapter: stdin closes, `GRACE`, then a kill; its exit reaches every open session.

## Gotchas
- An old CLI is refused for every kind, a chat too; direct Claude only warns a chat
  ([core::claude](../../core/src/claude.md)).
- A second client initializing a session's host tools ends that session with a failed turn.
- `Full` by flag is pinned in the mode option: the session cannot switch into or out of it.
- `config_of` starts drafts, Codex participants and an untrusted `Full` in `ask`.
- An adapter's exit that the host did not ask for is `Exited` for each session, including opens
  it died under; a requested shutdown is `Closed`.
- `stop_task` does nothing. An image goes only to an agent that takes images, else the prompt is
  refused.
- Codex sends a command's output in pieces in `terminal_output_delta`; the feed keeps its last
  64 KiB. Codex asks with the call's id alone, hence the earlier-update fill.
- Codex's past, archive and transcript go to `backend::codex()`. Antigravity's delete is local
  (`chat_index` drops ownership); its past lists only chats Detached's index knows.
- Model choices come from the `model` option; `thought_level` and `reasoning_effort` both map to
  `effort`; mode values are canonicalized per provider.

## Tests
`crates/acp/src/tests.rs` on `fake_acp` (`crates/fakes/src/bin/fake_acp.rs`): e.g.
`a_turn_streams_its_text_and_ends_after_its_updates`,
`trusted_chats_have_separate_adapters_and_scratch`,
`a_tracked_session_waits_for_its_adapter_to_exit_while_the_other_adapter_stays`,
`a_second_initialize_ends_the_session_and_refuses_its_tools_after`,
`a_codex_prompt_uses_a_model_switch_still_waiting_for_its_ack`,
`antigravity_chat_and_council_full_use_separate_processes_and_refuse_live_full_switch`,
`an_adapter_s_slot_goes_with_its_last_session`. Run `cargo test -p detached-acp`.
