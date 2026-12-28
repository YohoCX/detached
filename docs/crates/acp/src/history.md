---
checked: 2026-12-07
covers:
  - crates/acp/src/history.rs
---
# detached_acp::history

## Purpose

Reads Antigravity chat listings and transcripts from its log files, without starting the agent.

## Public API

- `past(core, folders, known)` lists the Antigravity chats in Detached's chat index whose cwd is
  one of `folders`, titled by their first user line.
- `transcript(core, id)` returns the conversation's user, thought, text and tool updates.

## Flow

1. Read `~/.gemini/antigravity-cli/brain/<id>/.system_generated/logs/`, preferring
   `transcript_full.jsonl` over `transcript.jsonl`.
2. Strip the `<USER_REQUEST>` wrapper; read each planner response's thinking, calls and text.
3. A following model `GENERIC` record at step `s` fills the call at `s - step - 1` of that
   response's batch with its output or error and status.

## Gotchas

- Any other record type ends the batch; a missing result leaves its call completed without output.
- Invalid JSON lines are skipped, and so is a line longer than an agent may write (`proc::MAX_LINE`).

## Tests

`antigravity_past_and_transcript_read_passively_from_disk_and_delete_is_local` in
`crates/acp/src/tests.rs`: parallel calls, a missing output, an error, a result outside its batch.
Run `cargo test -p detached-acp antigravity`.
