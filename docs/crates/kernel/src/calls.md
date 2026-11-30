# crates/kernel/src/calls.rs

## Purpose

`kernel::calls` dispatches named requests to the kernel captured by a `Scope`. Local and remote
queries share handlers on `blocking::run` workers. Activity cancellation runs on the host GPUI context.

## Public API

- `Call` — serde variants for repository status, working line counts, logs and host operation cancellation.
- `Machine` and `ScopeId` — identifies a local or host workspace. `ScopeId::ui_key` gives it a
  persistent client key.
- `Scope` — clonable workspace identity and route captured when a query starts.
- `Scope::local(workspace)` — dispatches against the calling kernel.
- `Scope::remote(machine, workspace, open)` — constructs a byte-pipe route.
- `Scope::loopback(machine, workspace, host)` — constructs a route to a kernel in the same process.
- `Scope::status(cx, repo)` — returns a task for the repository status or an error.
- `Scope::working_line_counts(cx, repo)` — returns a task for the per-file Git diff counts.
- `Scope::log(cx, repo, query, on_batch)` — returns a cancellation handle and a task for the log's
  truncation flag. Calls `on_batch` on the client's app context.
- `Pipe` — bounded send and receive channels of complete byte frames.
- `Pipe::pair()` — creates two connected ends.
- `serve(cx, pipe, endpoint)` — serves one request from an endpoint authenticated by the transport.
- `serve_local(cx, pipe)` — serves a trusted, in-process pipe.
- `Scope::open_pty`, `attach_pty` and `close_pty` open, subscribe to and stop a [hosted terminal](pty.md).
- `Scope::check_host_update` and `HostUpdateTarget::confirm` read the host release offer and
  submit a confirmed update or restart through the authenticated subscription.
- `WriteOutcome<T>` — confirmed result, refusal, or unknown outcome after a lost acknowledgment.

## Flow

1. A remote query opens a pipe and sends its request ID, workspace, version and call arguments.
   A route from `Remote::scope()` includes the current subscription ticket. The host requires
   a live ticket from the same endpoint and workspace for network calls and PTY attachments.
2. The serving kernel allocates its own core operation ID and dispatches the call on a blocking
   worker. The machine selects the client's route and the workspace travels with the request.
   Status, working line counts and log use the supplied repository path.
3. The dispatcher forwards ordered Git log chunks, then returns a typed status, log result or
   refusal. The client delivers ready chunks at most once per `blocking::FRAME` and resolves the
   task after the last batch.
4. Dropping the query handle marks a call cancelled before it is sent or sends a cancellation
   frame with the request ID. The host cancels its operation and wakes any blocked log sender.
5. A write requires a live subscription. The host runs accepted work independently of the
   reply task, whose client can resolve to `WriteOutcome::Unknown` on loss or timeout. An
   installation can take longer than the ordinary write timeout, so its caller waits while the
   subscription stays alive.

## Gotchas

- Frames use a four-byte big-endian payload length and JSON, with a 32 MiB payload limit shared
  with the [iroh transport](../../remote/src.md) through `calls::MAX_FRAME`.
- The byte pipe is ordered and carries one request. The serving kernel requires matching
  cancellation IDs and the client requires matching reply IDs.
- An early cancellation skips the Git call and returns `Error::Cancelled`. A dropped pipe or
  expired subscription cancels a query and releases the receiver. A status read inside Git can finish.
- `Remote::connect` and `Remote::loopback` provide the subscription and readiness gate for workspace calls.

## Tests

`crates/kernel/src/calls.rs` covers distinct host and client repos in two headless kernels,
ordered Git log batches, final results and refusals, early cancellation, cancellation by request
ID, malformed frames, and write retention and host-op cancellation after a lost acknowledgment.
The owner's kernel test gate runs these tests.
