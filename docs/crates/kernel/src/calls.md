# crates/kernel/src/calls.rs

## Purpose

`kernel::calls` dispatches named requests to the kernel captured by a `Scope`. Local and remote
queries share handlers on `blocking::run` workers. Activity cancellation runs on the host GPUI context.

## Public API

- `Call` — serde variants for repository queries, logs, scoped edits and host operation cancellation.
- `Machine` and `ScopeId` — identifies a local or host workspace. `ScopeId::ui_key` gives it a
  persistent client key.
- `Scope` — clonable workspace identity and route captured when a query starts.
- `Scope::local(workspace)` — dispatches against the calling kernel.
- `Scope::remote(machine, workspace, open)` — constructs a byte-pipe route.
- `Scope::loopback(machine, workspace, host)` — constructs a route to a kernel in the same process.
- `Scope::status(cx, repo)` — returns a task for the repository status or an error.
- `Scope::working_line_counts(cx, repo)` — returns a task for the per-file Git diff counts.
- `Scope::folders(cx, path)` — lists the target machine's subfolders at an absolute path or its home.
- `Scope::branches(cx, repo)` — returns the local and remote-tracking branches of a checkout.
- `Scope::edit_workspace(cx, edit)` — applies a `WorkspaceEdit`, returning the ID for a workspace save
  or when adding a folder through the default workspace.
- `Scope::edit_branch(cx, repo, edit)` — applies a `BranchEdit` and returns a `BranchResult` with the
  checkout or delete details when applicable.
- `Scope::sync(cx, repo, op)` — fetches, pulls or prunes, returning a `PullResult` for a pull.
- `Scope::worktree_recipe(cx, repo)` — reads a worktree recipe's path and trust status.
- `Scope::edit_worktree(cx, repo, edit)` — creates or removes a worktree and returns its
  `WriteOutcome`.
- `Scope::worktree_candidates`, `preview_provision` and `inspect_worktrees` — load adoption
  candidates, creation previews and cleanup inspections on the workspace's machine.
- `Scope::edit_session` — applies adoption, rename, membership, archive, resume or assembly to
  a host workset and returns the saved manifest when the caller needs it.
- `Scope::run_workset` — runs a provisioning, cleanup or recreation job and returns its
  manifest, cancellation state and any failure. The operation tag identifies its Activity row.
- `Scope::log(cx, repo, query, on_batch)` — returns a cancellation handle and a task for the log's
  truncation flag. Calls `on_batch` on the client's app context.
- `Pipe` — bounded send and receive channels of complete byte frames.
- `Pipe::pair()` — creates two connected ends.
- `serve(cx, pipe)` — serves one named request or one workspace subscription on the owning kernel.
- `WriteOutcome<T>` — confirmed result, refusal, or unknown outcome after a lost acknowledgment.

## Flow

1. A remote query opens a pipe and sends its request ID, workspace, version and call arguments.
   A route from `Remote::scope()` includes the current subscription ticket.
2. The serving kernel allocates its own core operation ID and dispatches the call on a blocking
   worker. The machine selects the client's route and the workspace travels with the request.
   Status, working line counts and log use the supplied repository path.
3. The dispatcher forwards ordered Git log chunks, then returns a typed result or refusal.
   The client delivers ready chunks at most once per `blocking::FRAME` and resolves the
   task after the last batch.
4. Dropping the query handle marks a call cancelled before it is sent or sends a cancellation
   frame with the request ID. The host cancels its operation and wakes any blocked log sender.
5. A remote write requires a live subscription. The host acknowledges acceptance separately
   from the result, then runs the work independently of the reply task. A drop before the result
   leaves the client with an unknown outcome. Repository edits refresh the host's scoped projection.
6. Git sync and worktree writes start an Activity operation on the serving kernel and use its
   core locks and cancellation flag. Confirmed pulls compare the preview against the live checkout
   under the Git locks. Worktree creation resolves the main checkout and managed root from the
   host's listing. Worktree edits trigger a host rescan, including after a partial failure.
7. Workset provisioning starts its Activity operation on the serving kernel. It creates the
   manifest and provisions its members within the same request. Confirmed recreation also
   runs through to reopening the session. The serving kernel publishes the resulting listing.

## Gotchas

- Frames use a four-byte big-endian payload length and JSON, with a 32 MiB payload limit.
- The byte pipe is ordered and carries one request. The serving kernel requires matching
  cancellation IDs and the client requires matching reply IDs.
- An early cancellation skips the Git call and returns `Error::Cancelled`. A dropped pipe or
  expired subscription cancels a query and releases the receiver. A status read inside Git can finish.
- `Remote::connect` and `Remote::loopback` provide the subscription and readiness gate for workspace calls.
- Session archive and removal check the serving kernel for live work. A removal also checks
  the inspected member's identity against the current manifest.

## Tests

`crates/kernel/src/calls.rs` covers distinct host and client repos in two headless kernels,
ordered Git log batches, final results and refusals, early cancellation, cancellation by request
ID, malformed frames, and write retention and host-op cancellation after a lost acknowledgment.
`crates/kernel/src/calls/repos.rs` covers folder browsing, workspace edits and checkout through an
inactive host workspace. The owner's kernel test gate runs these tests.
`crates/kernel/src/calls/git.rs` covers stale confirmation, fetch, fast-forward and prune through
an inactive host workspace.
`crates/kernel/src/calls/worksets.rs` covers stale assembly approval and publishing a workset
through an inactive host workspace. The loopback case in `crates/app/tests/sessions.rs` creates,
opens, renames, archives and recreates a host workset while the host window stays in its own session.
