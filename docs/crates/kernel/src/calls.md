---
checked: 2026-12-07
covers:
  - crates/kernel/src/calls.rs
  - crates/kernel/src/calls
  - crates/kernel/src/ports.rs
  - crates/core/src/os/ports.rs
---
# crates/kernel/src/calls.rs

## Purpose

`kernel::calls` runs named requests (`Call`) on the kernel a `Scope` captured: in process for the
local workspace, over a byte pipe for a host. Both sides share one dispatcher on `blocking` workers.

## Public API

- `Scope::local(workspace)`, `remote(machine, workspace, open)`, `loopback(machine, workspace, host)`
  — the route; `Remote::scope()` adds the subscription gate. `ScopeId`/`Machine` name it; `ScopeId::ui_key` persists it.
- Git and history queries: `status`, `working_line_counts`, `folders`, `branches`, `commit_details`,
  `branches_containing`, `commit_url`, `quick_open`, `available_files`, `sessions_for_mr`.
- File queries: `file_tree`, `read_file`, `inline_image`, `file_patch`, `compare_files`,
  `preview_docs`, `resolve_files` (in `calls/files.rs`).
- Settings-page queries: `read_settings`, `env_overrides`, `read_sharing`, `process_definitions`,
  `check_network`, `check_host_update`; chat, Council and forge reads live in their submodules.
- `Scope::ports` (`Call::Ports` → `Reply::Ports`) and `kernel::ports::listening(cx, scope)` (polled
  every 3 s while held): lists listening TCP sockets on that machine (`core::os::ports::listening`),
  mapped to `Owner::Process` (running defined processes via `ProcessSnapshot`), `Owner::Terminal`
  (live PTY tabs) or `Owner::Other`, with Detached's own PID dropped and `127.0.0.1`/`::1`/
  `0.0.0.0`/`::` listeners marked forwardable while non-dialable listeners are marked not
  forwardable.
- Streams: `log` and `find` return a `QueryId` (dropping it cancels) and a task for the truncation
  flag; batches reach `on_batch` on the client's app context.
- Writes go through `edit` (`edit_workspace`, `edit_branch`, `sync`, `edit_worktree`, `edit_session`,
  `run_workset`, `save_file`, `edit_settings`, `edit_env`, `edit_sharing`, `edit_process`, ...).
- `WriteOutcome<T>` — `Confirmed`, `Refused` or `Unknown` (acknowledgment lost); `edit` turns
  `Unknown` into an error.
- `Scope::open_pty`, `attach_pty`, `close_pty` — a [hosted terminal](pty.md).
- `HostUpdateTarget::confirm` — a host update or restart, refused if the host rebooted since the check.
- `Pipe::pair()`, `serve(cx, pipe, endpoint)` (authenticated peer), `serve_local(cx, pipe)` (in process).

## Flow

1. A local call runs `dispatch`/`dispatch_write` directly. A remote one opens a pipe (5 s timeout)
   and sends `Request::Start` with request id, workspace, version, subscription ticket and call.
2. The host refuses a peer without device access or on another protocol version. Any network call,
   and any write, needs a live subscription ticket from the same endpoint and workspace.
   Council history refuses a repo outside the workspace.
3. A query runs under a host op id; streamed rows or matches go back in order, then a final reply.
   The client batches chunks per `blocking::FRAME` (or 512 items) before `on_batch`.
4. Dropping the `QueryId` either marks the request cancelled before sending or sends
   `Request::Cancel { id }`; the host cancels its op and unblocks the stream sender.
5. A write is acknowledged with `Reply::Accepted` (12 s timeout), then runs on the host whatever
   happens to the pipe; the result follows. A drop after acceptance is `WriteOutcome::Unknown`.
6. Git sync, worktree, workset and MR fetch writes run as Activity ops on the serving kernel,
   under its Git locks and cancel flag; their results invalidate scoped resources there, which
   the subscription publishes to clients.

## Gotchas

- Frames: four-byte big-endian length plus JSON, at most `MAX_FRAME` (32 MiB), shared with the
  [iroh transport](../../remote/src.md). Chat transcripts go in 256 KiB pages up to 128 MiB (`calls/pages.rs`).
- One pipe carries one request; ids must match on both sides or the frame is invalid.
- A write cancelled before sending is refused as invalid; writes cannot be cancelled by dropping.
- A dropped pipe or lost subscription cancels a query; a Git status read already running finishes.
- Confirmed pulls, restores, item moves and remote saves recheck a preview id, hash or base digest
  on the host before writing.
- `EditSession::Delete` and `WorksetQuery::DeletePreview` delete archived sessions on the
  host: worktrees and branches, then chats, then the record. They do not bump the protocol: a host
  that predates them drops the pipe on the request, and `Scope::preview_delete` turns that into
  "update the host" (the preview is always the first call, so no delete is sent to it).
- Session archive and the removal of any worktree refuse while live chats, tasks, Councils,
  processes, terminals or ops use it.
- `WorksetQuery::InspectTree` tells what goes with a worktree outside a mission. A host whose
  `Version.level` is lower is not asked: `Scope::inspect_worktree` gives `None`.
- What the core says and the app tells apart is a type of `core::said`. It crosses the link as its words,
  so the words of an older machine become the type there and nowhere else.
- `Scope::call_machine` tells the name of the machine; a request that cannot reach it says that name.
- Env values travel in write requests only; replies, snapshots and refusals never carry them.

## Tests

- `crates/kernel/src/calls.rs`: `loopback_reads_the_host_and_streams_in_order`,
  `dropping_a_started_query_sends_its_request_id`, `frames_require_one_complete_payload`,
  `an_accepted_write_survives_a_lost_ack_and_reconnect_without_replay`,
  `a_host_pty_keeps_its_shell_and_size_when_the_client_leaves`.
- `calls/tests.rs`: `a_refusal_an_older_host_says_in_words_is_told_apart`; `crates/app/tests/remote_links.rs`:
  `a_machine_that_is_away_is_named_in_what_it_could_not_do`.
- `calls/repos.rs`, `calls/git.rs`: inactive host workspace edits, checkout, confirmed sync.
- `calls/worksets.rs`: provisioning progress, `remote_assembly_rechecks_the_preview_and_publishes_in_its_own_workspace`.
- `calls/history.rs`: `history_and_search_use_the_host_when_git_at_the_same_path_differs`.
- `calls/files.rs`: host Git and checkouts for file reads, `a_host_save_with_a_lost_reply_can_be_reconciled_and_retried`.
- `calls/pages.rs`: paging limits. `crates/kernel/src/session/tests.rs`: racing asks, stale restores.
- `crates/app/tests/sessions.rs`: host workset create, open, rename, archive and recreate.
- Run: `cargo test -p detached-kernel calls`.
