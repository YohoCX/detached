# crates/core/src/codex.rs

## Purpose

Runs the user's `codex` CLI as a blocking backend for chats, Council participants and one-turn
drafts such as commit messages. A process owns one live conversation. The backend translates
between Codex and the session events used by Detached.

## Public API

- `backend::codex()` returns the `Backend` for open, resume, past, transcript and archive.
- `adapters::Config::codex_acp` selects the existing adapter for new opens. Both paths use the
  same provider and conversation IDs.

## Flow

1. Start probes the CLI version, initializes the connection, reads the effective project
  configuration and lists models. The thread opens with the requested mode, model and effort.
2. Each setting change waits for a bounded acknowledgement. The backend publishes the confirmed
  setting before returning its acknowledgement to the kernel. A wake prompt requires its mode
  confirmed. A missing reply lets the kernel retry the wake before sending a prompt.
3. A turn streams text, reasoning, tool output and usage. Codex's approval and question requests
  become the session's ask cards. Replies keep the server's request ID.
4. Stop interrupts the active turn and waits for background-terminal cleanup before ending it.
  Individual tasks can be stopped by their process ID. The next prompt uses the open thread. A
  Council participant's process retains its exit guard until it is reaped.
5. The passive archive reads Codex's active and archived rollouts without launching a process.
  Resume keeps the thread ID and replays paginated turns, with the rollout as a fallback.
  Deleting an owned chat archives its Codex thread.
6. Continue in terminal passes the thread ID to the configured CLI as `codex resume <id>`
  after Detached closes its thread connection. The chat reads new rollout entries on CLI exit.
7. The direct backend reads account limit windows at open and after a turn when the opening
  read succeeded. It also accepts account limit updates while the connection is open.

## Gotchas

- Chats load their project layer only after Detached's trust check. An untrusted participant uses
  a private Codex home and an explicit read-only reviewer profile with its deny paths. Verifiers
  and drafts run read-only with approvals disabled.
- A session chat starts in its scratch directory. Trusted session checkouts are additional
  writable roots in workspace-write mode and are passed again with turn and mode settings.
- Configured MCP servers are disabled for the thread. The host tools' loopback URL travels in
  thread configuration over stdin. Its tool calls have a one-hour timeout for gates and owner
  approvals. The route is revoked when the connection closes.
- After a missed setting reply, prompts use the last confirmed settings. A failed interrupt or cleanup
  deadline ends the connection so that its process can be reaped.
- The direct backend's capability probe returns models, efforts and account information. Codex's
  terminal command menu is specific to its CLI.

## Tests

`fake_codex` drives startup, mode acknowledgements and timeouts, approvals, questions, host
tools, output, Stop, exit guards, usage and history. Kernel tests cover the chat and probe entry
points.
`crates/app/tests/chat.rs` exercises Codex selection, command output and Stop through the composer.
The owner's `make codex-live` exercises the installed CLI and its sandbox.
