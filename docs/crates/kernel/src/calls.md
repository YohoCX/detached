# crates/kernel/src/calls.rs

## Purpose

`kernel::calls` dispatches repository status and log queries to the kernel captured by a `Scope`.
Both routes use the same handlers on `blocking::run` workers.

## Public API

- `Call` — serde variants for repository status and log arguments.
- `Machine` and `ScopeId` — identifies a local or host workspace. `ScopeId::ui_key` gives it a
  persistent client key.
- `Scope` — clonable workspace identity and route captured when a query starts.
- `Scope::local(workspace)` — dispatches against the calling kernel.
- `Scope::remote(machine, workspace, open)` — opens a fresh byte pipe for each request.
- `Scope::loopback(machine, workspace, host)` — connects to a host kernel in the same process.
- `Scope::status(cx, repo)` — returns a task for the repository status or an error.
- `Scope::log(cx, repo, query, on_batch)` — returns a cancellation handle and a task for the log's
  truncation flag. Calls `on_batch` on the client's app context.
- `Pipe` — bounded send and receive channels of complete byte frames.
- `Pipe::pair()` — creates two connected ends.
- `serve(cx, pipe)` — handles one request on the owning kernel and reports transport failures.

## Flow

1. A remote query opens a pipe and sends its request ID, workspace and call arguments.
2. The serving kernel allocates its own core operation ID and dispatches the call on a blocking
   worker. The machine selects the client's route and the workspace travels with the request.
   Status and log use the supplied repository path.
3. The dispatcher forwards ordered Git log chunks, then returns a typed status, log result or
   refusal. The client delivers ready chunks at most once per `blocking::FRAME` and resolves the
   task after the last batch.
4. Dropping the query handle marks a call cancelled before it is sent or sends a cancellation
   frame with the request ID. The host cancels its operation and wakes any blocked log sender.

## Gotchas

- Frames use a four-byte big-endian payload length and JSON, with a 32 MiB payload limit.
- The byte pipe is ordered and carries one request. The serving kernel requires matching
  cancellation IDs and the client requires matching reply IDs.
- An early cancellation skips the Git call and returns `Error::Cancelled`. A dropped pipe
  cancels the operation and releases the receiver. A status read already inside Git can finish.

## Tests

`crates/kernel/src/calls.rs` covers distinct host and client repos in two headless kernels,
ordered Git log batches, final results and refusals, early cancellation, cancellation by request
ID and malformed frames. The owner's kernel test gate runs these tests.
