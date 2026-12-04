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
- `Scope::working_line_counts(cx, repo)` — per-file Git diff counts; `compare_line_counts` takes a `base`.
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
- `Scope::commit_details(cx, repo, shas, comparison)` — reads a commit and changes for a
  selection, working-tree comparison or Quick Look preview.
- `Scope::branches_containing(cx, repo, sha)` and `Scope::commit_url(cx, repo, sha)` — resolve
  containing branches and a forge link on the selected kernel.
- `Scope::find(cx, repos, rev, query, on_batch)` — streams matches to the client and returns a
  cancellation handle and a task for the truncation flag.
- `Scope::quick_open(cx, repos, rev, query, limit)` — ranks matching paths on the selected kernel.
- `Scope::available_files(cx, files)` — checks recent file locations against checkout boundaries.
- `Scope::file_tree`, `read_file`, `inline_image`, `file_patch` and `compare_files` read and
  compare files. `Scope::preview_docs` lists indexed docs and README availability.
  `Scope::resolve_files` matches absolute paths to checkouts or loose files on that machine.
- `Scope::save_file` and `Scope::edit_file_settings` write through the same scope and return a
  `WriteOutcome`. Remote saves check the editor's base digest against the file on the host.
- `Scope::sessions_for_mr(cx, number)` — matches the serving workspace's sessions by MR number.
- `Scope::open_chat`, `chat_action` and `answer_ask` open a host conversation and apply commands
  using chat, session-entry and ask IDs. `Scope::chat_history`, `chat_archive`,
  `chat_transcript` and `edit_chat_history` read and change its history. Archive replies identify a conversation’s recorded session and the host's scratch-folder owners.
- `Scope::stop_agent` stops a live agent by its session-entry ID in the serving workspace.
- `ChatAction::Messages` changes group membership or wake preference for the current entry.
  The host resolves the conversation and confirms the write after saving it.
- `Scope::chat_attachments` loads attachments selected from the host's files.
- `Scope::start_council`, `council_action` and `council_history` start a host run, control it by
  its scoped ID and read its history.
- `Scope::preview_fix` and `fix_action` preview and apply Council Fix actions by finding ID.
- `Scope::preview_acceptance` and `accept_session` review a session's commits on its serving
  kernel and apply the selected check, local merge or push and MR set.
- `Scope::draft_commit_message` and `cancel_commit_draft` control a Review draft on the same
  kernel. The quota resource uses `ReadLimits` to load that machine's persisted windows.
- `Scope::create_mr`, `edit_forge` and `mr_comparison` — submit forge forms and actions or compare an
  MR on the selected kernel, with a named fetch for missing refs.
- `Scope::read_settings`, `edit_settings` and `verify_account` — load account and Git page data,
  save account or Git options, and validate credentials on the selected kernel.
- `Scope::env_overrides` and `edit_env` — read repository and checkout variable names and
  change profiles or overrides on the selected kernel. The settings snapshot carries global names.
- `Scope::read_sharing` and `edit_sharing` — load repository sharing and apply item, default,
  acceptance or Council edits on the selected kernel.
- `Scope::process_definitions` and `edit_process` — read definitions and apply definition or run
  changes on the selected kernel.
- `Pipe::pair()` creates two connected ends with bounded channels of complete byte frames.
- `serve(cx, pipe, endpoint)` — serves one authenticated request until it completes or the app closes.
- `serve_local(cx, pipe)` — serves a trusted, in-process pipe.
- `Scope::open_pty`, `attach_pty` and `close_pty` open, subscribe to and stop a [hosted terminal](pty.md).
- `Scope::check_host_update` and `HostUpdateTarget::confirm` read the host release offer and
  submit a confirmed update or restart through the authenticated subscription.
- `Scope::check_network` requests a fresh network report from the serving kernel's transport.
- `WriteOutcome<T>` — confirmed result, refusal, or unknown outcome after a lost acknowledgment.

## Flow

1. A remote query opens a pipe and sends its request ID, workspace, version and call arguments.
   A route from `Remote::scope()` includes the current subscription ticket. The host requires
   a live ticket from the same endpoint and workspace for network calls and PTY attachments.
2. The serving kernel allocates its own core operation ID and dispatches the call on a blocking
   worker. The machine selects the client's route and the workspace travels with the request.
   Status, line counts and log use the supplied repository path.
3. The dispatcher forwards ordered Git log rows or search matches, then returns a typed result
   or refusal. The client collects chunks for up to one `blocking::FRAME` and resolves the task
   after the last batch.
4. Dropping the query handle marks a call cancelled before it is sent or sends a cancellation
   frame with the request ID. The host cancels its operation and wakes any blocked stream sender.
5. A remote write requires a live subscription. The host acknowledges acceptance separately
   from the result, then runs the work independently of the reply task. A drop before the result
   leaves the client with an unknown outcome. Once acceptance arrives, the client waits for the
   result while the subscription stays alive. Repository edits refresh the host's scoped projection.
6. Git sync and worktree writes start an Activity operation on the serving kernel and use its
   core locks and cancellation flag. Confirmed pulls compare the preview against the live checkout
   under the Git locks. Worktree creation resolves the main checkout and managed root from the
   host's listing. Worktree edits trigger a host rescan, including after a partial failure.
7. Workset provisioning starts its Activity operation on the serving kernel. It creates the
   manifest and provisions its members within the same request. Confirmed recreation also
   runs through to reopening the session. The serving kernel publishes the resulting listing.
8. Chat commands run against the host's live chat and session chain. A prompt receipt identifies
   one submission through reconnect. Restore uses the host's stored plan and checks its preview
   ID before it reaches the Git lock.
9. Forge writes use the selected kernel's forge configuration and publish scoped resource
   invalidations. An MR fetch runs as a cancellable Activity operation on that kernel.
10. Account and Git writes run against the selected kernel's core. Account replies carry metadata
    and verification results. The host settings subscription publishes the revision after a save.
11. Env and Sharing reads resolve paths on the serving kernel. Repository sharing writes
    invalidate status there. Item moves and acceptance check the current content against the
    hash sent by the editor.
12. Process definition queries read the serving store. Start, stop and restart run on the serving
    GPUI context. Definition edits invalidate the held definition resources across clients.

## Gotchas

- Frames have a four-byte big-endian length prefix and a 32 MiB payload limit shared with the [iroh transport](../../remote/src.md).
  Subscription messages and transcript replies allow up to 128 MiB of JSON across 256 KiB pages on send and receive.
- The byte pipe is ordered and carries one request. The serving kernel requires matching
  cancellation IDs and the client requires matching reply IDs.
- An early cancellation skips the Git call and returns `Error::Cancelled`. A dropped pipe or
  expired subscription cancels a query and releases the receiver. A status read inside Git can finish.
- `Remote::connect` and `Remote::loopback` provide the subscription and readiness gate for workspace calls.
- Session archive and removal check for live chats, background tasks, Councils, plan loops in any phase,
  processes, terminals and operations on the serving kernel. A removal checks the inspected member against the current manifest.
- Env write requests carry supplied values. Replies, settings snapshots and credential store
  refusals keep them out of view data and diagnostics.

## Tests

`crates/kernel/src/calls.rs` covers distinct host and client repos, ordered log batches, refusals,
early and request-ID cancellation, malformed frames and retained writes after a lost acknowledgment.
`crates/kernel/src/calls/repos.rs` and `crates/kernel/src/calls/git.rs` cover folder browsing,
workspace edits, checkout, stale confirmation, fetch, fast-forward and prune for an inactive host workspace.
`crates/kernel/src/calls/worksets.rs` covers per-repo provisioning progress, stale assembly approval,
publishing through an inactive host workspace and archive refusal while a hosted terminal uses a member.
`crates/app/tests/sessions.rs` covers creating, opening, renaming, archiving and recreating a host
workset while the host window stays in its own session.
`crates/kernel/src/calls/history.rs` covers commit details, ordered matches, in-flight cancellation,
Quick Open and branch creation when Git resolves the same path to different repositories.
`crates/kernel/src/calls/files.rs` covers historical trees, lazy ignored folders, text, images,
patches, comparisons, checkout selection and remote save conflicts after a lost acknowledgement.
`crates/kernel/src/session/tests.rs` covers two clients racing to answer asks and stale restores.
`crates/kernel/src/secrets.rs` and `crates/kernel/src/sharing.rs` cover loopback edits, locked credentials, host worktree resolution and stale item acceptance.
