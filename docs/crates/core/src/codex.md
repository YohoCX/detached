---
checked: 2026-12-07
covers:
  - crates/core/src/codex.rs
  - crates/core/src/codex
---
# core::codex

## Purpose

Direct Codex: the user's `codex app-server` as a blocking backend for chats, Council participants
and one-turn drafts. One process owns one live thread.

## Public API

- `backend::codex()`: open, resume, past, archive_past, transcript and delete.
- `adapters::Config::codex_acp` switches new opens to the ACP adapter; ids stay the same.

## Flow

1. Start checks the CLI version, initializes, reads the effective config, lists models and opens
   the thread with mode, model and effort, then verifies the granted sandbox and approvals.
2. A setting change waits for its acknowledgement before later prompts. A wake prompt needs its
   mode confirmed; an unanswered ack is left for the kernel to retry.
3. A turn streams text, reasoning, tool output and usage. Approvals and questions become ask
   cards whose answers reuse the server's request id.
4. Stop interrupts the turn and cleans its background terminals (a refused clean is an
   `Update::Note`); the thread stays open. One task
   can be stopped by process id.
5. Past and archive read active and archived rollouts without a process. Resume replays the
   thread's turns, falling back to the rollout. Deleting an owned chat archives its thread.
6. Continue in terminal runs `codex resume <id>`.
7. Limits are read at open and after each turn while that works; updates are forwarded. A request
   waits `WAIT` (5 s), `turn/start` 60 s; a turn's end waits 2 s for the limits read, and a later
   answer only updates them.

## Gotchas

- A chat runs only in a trusted repo (Codex loads the project layer itself); WSL is refused.
- An untrusted participant gets a private `CODEX_HOME` and the read-only `detached-reviewer`
  profile with its deny paths. Verifiers and drafts run read-only.
- A session chat starts in its scratch dir; trusted checkouts are writable roots, passed again
  with every turn and setting change.
- Configured MCP servers are disabled. The host tools' loopback URL goes in the thread config over
  stdin, with a one-hour tool timeout; the route closes with the connection.
- A turn that ignores Stop, or a lost connection, ends the process so it is reaped. A
  participant's process keeps its exit guard until then.

## Tests

`crates/core/src/codex/tests.rs` on `fake_codex`; `direct_codex_shows_command_output_and_stop_keeps_the_chat_open`
in `crates/app/tests/chat.rs`. Run `cargo test -p detached-core codex::`; the owner's
`make codex-live` runs the real CLI.
