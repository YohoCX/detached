---
checked: 2026-12-02
---
# crates/acp/src/history.rs

## Purpose

Reads Antigravity conversation listings and transcripts directly from its local log files.
The backend uses these functions when Detached opens Chats or reads a past conversation.

## Public API

- `past(core, folders, known)` returns indexed Antigravity chats for those folders.
- `transcript(core, id)` returns the conversation's user, assistant and tool updates.

## Flow

1. Prefer `transcript_full.jsonl` over `transcript.jsonl` in the conversation's log directory.
2. Strip the user request wrapper and read the planner response's text, thinking and calls.
3. Match each subsequent model `GENERIC` record to the call at its step offset within the
   planner response's batch. Apply its output and status to the existing tool row.

## Gotchas

- The log has step indices for the call batch and its result records. Missing steps leave
  gaps, and a new non-result record ends the batch.
- Reads skip invalid JSON and reject records larger than 8 MiB.

## Tests

`antigravity_past_and_transcript_read_passively_from_disk_and_delete_is_local` in
`crates/acp/src/tests.rs` covers parallel calls, a missing output, an error and a result
outside its batch.
