---
checked: 2026-12-07
covers:
  - crates/core/src/backend.rs
---
# core::backend

## Purpose
The one seam between a session and its provider's protocol: the `Backend` and `Session` traits
and a session's types, in a session's terms. The kernel picks a backend per provider with
`session::backend_for` (`crates/kernel/src/session.rs:3451`) from `adapters::Config::backend`:
`Direct` is [core::claude](claude.md), `Codex` is [core::codex](codex.md), `Acp` is
[detached_acp](../../acp/src/lib.md). Why one seam:
docs/decisions/2026-11-16-claude-direct-connection.md and 2026-11-27-codex-app-server.md.

## Public API
- `Name`: `Acp`, `Direct`, `Codex`. `direct()`, `codex()`: the two core backends.
- `Backend`: `open`, `resume`, and defaults that refuse: `past`, `transcript`, `delete`, `probe`
  (`reprobe` calls `probe`); `archive_past` runs `past` per folder; `caps()` is empty by default.
- `Session`: `prompt`, `prompt_in_mode`, `cancel`, `set`/`set_with_ack`, `abandon_setting_ack`,
  `stop_task`, `process_tree`. Dropped, it closes.
- `Spec`: what a session wants (provider, folder, `Kind`, trust, mode, model, effort, tools,
  skills, sandbox, deadline, exit guard, WSL distro). `Spec::new` starts untrusted in `Ask`.
- `Kind`: `Chat`, `Verifier`, `Untrusted`, `Draft`: what of the repo's and user's settings loads.
- `Mode`: the five modes shared by every provider; `parse` also takes saved wire ids.
- `Event`: `Opened`, `Update`, `Ask` with its `Reply`, `Ended`, `Closed`, `Exited`.
- `Update`: text, thought, tools, usage, limits, config, mode, commands, tasks, `Lacks`, `Trust`, `Note`,
  `Refused`, `TurnBegan` (the agent began a turn nobody prompted; `Ended` closes it, Claude only),
  and `PastTurn`/`Attached` for history.
- `Tools`: the host's tool calls; a backend that runs one on a thread of its own wraps it in `with_end`,
  and a call that waits reads `call_ended` to give up when its agent is gone.
- `Ask`, `Answer`, `Reply`; `Prompt`, `Part`, `Chip`, `ChipKind`; `Caps`, `Sandbox`, `Probe`.
- `Opened`, `Config`, `Model`, `Account`, `Limit`, `Task`, `Past`, `History`, `Turn`,
  `TurnConfig`, `Failure`, `Cause`, `Exit`, `StopReason`, `Piece`, `Tool`.
- `effort_label`, `tool_label`, `file_name`, `base64`, `random` (256 random bits as hex),
  `probe_dir` (a 0700 temp dir), `SESSION_CHAT_INSTRUCTIONS`, `codex_isolation`.

## Flow
1. The kernel builds a `Spec` and calls `open` or `resume` with an `Events` sink.
2. `Opened` comes first; on a resume the history follows as plain updates.
3. `prompt` sends a turn; its updates stream in the agent's order, then `Event::Ended` with the
   turn's model and effort.
4. A permission request comes as `Event::Ask` with a `Reply`; the host answers once.
5. `set_with_ack` switches model, effort or mode; the ack reports whether the agent set it.
6. Dropping the session closes it; `Closed` follows. An exit the host did not ask for is
   `Exited` with its code and stderr's end.

## Gotchas
- Nothing above this seam names a protocol: `no_protocol_word_is_named_above_the_seam` scans
  `crates/kernel/src` and `crates/app/src` for protocol words, test files aside.
- A dropped `Reply` answers `Cancel`. "Always" stays a host rule keyed by `Ask.key`; the agent
  only hears `Allow`.
- `Mode::Ask` is labelled "Manual". `Mode::parse` accepts legacy wire ids; each backend maps the
  canonical id to its own (docs/decisions/2026-11-25-antigravity-acp.md).
- `Caps.blocks` are the trust paths the backend keeps from reloading mid-turn: when only those
  moved, the turn goes on and its end ends the session (`crates/kernel/src/session.rs:2324`).
  `Caps.limits` gates the limits UI.
- Attachment texts are a contract: `Part::as_text`, `Prompt::label`, `Chip::label_of` and
  `Part::chip_of_text` must agree, or history shows files as user text.
- `Tool::update` merges a partial update into the call; `None` fields keep what was there.
- `Past.owned` is set only for chats Detached can prove it created.

## Tests
In `backend.rs`: `no_protocol_word_is_named_above_the_seam`,
`the_app_does_not_depend_on_the_acp_crate`, `modes_efforts_and_tool_labels_unify_across_providers`,
`a_probe_uses_a_private_directory`, `prompt_images_round_trip_as_base64`. Run
`cargo test -p detached-core backend::`.
