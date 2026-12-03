---
covers:
  - crates/kernel/src/host.rs
  - crates/kernel/src/host
  - crates/kernel/src/workset/assembly.rs
---
# kernel::host

## Purpose
The host tools' identity, `detached_read` query execution, session assembly, workers and checks through
`detached_act`. Queries use `crates/kernel/src/host/schema.graphql` and a kernel snapshot on the pool.
The session's host tools and `detached-cli q` use this execution path. `core::host` wraps it for MCP.

## Public API
- `Identity { subject, can, council, session, workset, repos }` — the caller's subject,
  allowed actions, run, conversation id, named session and repository scope
  (`crates/kernel/src/host.rs:35`). The conversation id selects the inbox and group.
- `Subject { repo, mr }` — a review's repo path and its MR number, if any.
- `Identity::owner()` — the local backing workspace, no action.
- `Identity::subject(repo, mr)` — that repo alone, that MR alone, no sessions; may
  `report_finding`, `report_verdict`, `done`.
- `Identity::of(kind, repo)` — the default chat actions include `proc`, `define`, `gate`,
  `send`, `watch` and `council`; every chat of a named session adds `assemble`, `work`, `loop`
  and `resume_loop`. `Verifier` and `Untrusted` get the repo's subject identity.
- `Identity::may(&Act)` — `Err("This session cannot <name>.")` unless the act's name is in `can`.
- `query(cx, who, query) -> Task<Result<Value>>` — the GraphQL answer `{data, errors?}`; `Err`
  when the query is refused (parse, subset, limits) (`crates/kernel/src/host.rs:121`).
- `Repo.docs(query: String!)` returns up to two hits from module index entries or the text of
  plans and decisions (`crates/kernel/src/host/exec.rs:575`).
- `playbook(name: String!, repo: String)` returns the named playbook. The optional `repo` is the
  path of a checkout in the read scope (`crates/kernel/src/host/exec.rs:186`).
- `Session::open_in_workset` binds a named session's chat to that workspace and session for
  `detached_act`'s `assemble` action. Assembly returns the session id and each requested
  worktree's repo, path, branch, state and error. An empty repo list returns the workspace's
  repo names and main checkout paths. The approval card shows the proposed scope when supplied.
- `gate` takes a checkout path in the chat's scope and returns `passed`, `exitCode`, `summary`,
  `logPath` and `logQuery` once the check exits (`crates/kernel/src/session.rs:335`).
- `work` dispatches a worker from any chat of a named session. See [worker dispatch](session/work.md).
- `loop` starts an approved plan. Its worker reports through `report_step` and the launching
  chat can retry a paused step with `resume_loop`. [Plan loop](session/plan_loop.md)
- `define` creates or changes a defined process of a repo in the chat's scope
  ([kernel::proc](proc.md)).
- `Session::ask_action` shows an action's card; in the chat's Auto or Full mode it answers it
  `Answer::Auto` at once and keeps the card as the record. `ask_user` always waits: a blocked
  Council and a plan's trust checkpoint use it
  ([decision](../../../decisions/2026-12-03-agents-in-auto-mode.md)).

## Flow
1. `query` builds a `Snap` on the main thread with an empty `Held`: repos, current repo,
   conversations and Councils cut to `who`, statuses as loaded, no MRs, skills, docs or processes
   (`crates/kernel/src/host.rs:198`).
2. `exec::run` runs on the pool: parse, `check` against the SDL, then `object` walks the
   selection and calls each field's resolver (`crates/kernel/src/host/exec.rs:108`).
3. A resolver missing data records a `Need` (`Status`, `Mrs(repo, open)`, `Skills`, `Docs` or `Processes`).
   The field becomes `null` with an error carrying its path (`crates/kernel/src/host/exec.rs:690`).
4. No needs: the answer is returned as is.
5. Otherwise `hold` takes one kernel `Interest` per distinct need: `forge::mrs` with
   `MrFilter::Open` or `All`, `skills::get(repo)`, `docs::get(repo)`, `proc::definitions(repo)`; statuses are not held, the repo loads them.
6. It polls every `FRAME` until `ready` (every held resource loaded, every needed status present)
   or `WAIT` (10 s) passed.
7. A second snapshot reads the held resources (MRs cut to the subject's MR), and the query runs
   again; its needs are dropped. `Held` and its interests drop when the task ends.

### Assembling a session

1. `preview_assembly` validates the workspace, named session and requested repos on the blocking
   pool. It prepares a preview of the managed worktree paths, branches, local ref choices and
   recipe steps.
2. The chat shows the proposal as a one-time ask. After approval, `assemble` checks the proposal
   again under the sessions lock and journals the pending members. It provisions them through
   the managed worktree flow, then publishes the session and rescans the workspace.
   The named workspace call uses the same scoped Activity operation and approval recheck.

### Session chats

New chat in a named session gives the conversation a persistent scratch directory under
`data/workspaces/<workspace>/sessions/<session>/chats/<chat>`. The tab and chat index keep its
path for resume and archive. Explicit checkout chats keep their own checkout as the cwd.

`Session::open_in_workset` recognizes scratch paths and uses `sessions::chat_repos` to resolve
the owning session's usable checkouts, including after a workspace switch. Host calls refresh
that scope from the manifest, so `detached_read` can see a newly assembled worktree during the
same turn. Repo reads, processes and watches use those checkouts. Conversation lists are
scoped by the owning session, and Council lists by its checkouts.

At launch and resume, the kernel checks trust in the scratch directory and the session's
checkouts. Claude loads the trusted checkouts with one `--add-dir` each. Codex uses additional
writable roots in workspace-write mode, and the adapter path sends additional directories when
opening or loading the conversation. The scratch has no repo-backed skills or snapshots.
Turn boundaries recheck membership and trust so the next turn can resume with the new roots.

A scratch chat's read tool advertises the four mission playbooks. The query can return a built-in
playbook before assembly. With a checkout path, the executor checks the scoped snapshot before
reading the repo override on the pool. See [playbooks](../../core/src/playbooks.md).

`gate` runs on the blocking pool. Stop and closing the chat cancel its operation. The returned
`logQuery` reads `repo.gateLog`, whose `nextOffset` continues a large log. Subject-only identities
are refused before the resolver opens the log. See [gate](../../core/src/processes/gate.md).

### Adding a field
- Add it to `schema.graphql` and its resolver row to `RESOLVERS`
  (`crates/kernel/src/host/exec.rs:174`), keyed by type and field name; a test fails on either alone.
- A resolver gets `(&Ctx, Node, args)` and returns `Out::Value`, `Out::Node` or `Out::List`;
  object types need a `Node` variant and its accessor.
- Data already in the kernel goes into `RepoSnap`/`SessionSnap`/`Snap`, filled in `snapshot`.
- Data a `Resource` loads on demand needs a `Need` variant pushed by a `Ctx` method, a `Held`
  entry made in `hold`, its check in `ready`, and its read in `snapshot`.
- Scope is applied in `snapshot`, never in resolvers.

## Gotchas
- The executor uses scoped data from `Snap` and its handles for git and repo store reads. It never
  reads entities.
- A subject's MR filter is `s.mr == Some(number)`: `subject(repo, None)` sees `mrs` as `[]`, not
  all (`crates/kernel/src/host.rs:390`).
- `repo(path)` for a repo outside the scope is `null` without an error.
- `mrs(state: OPENED)` holds the open list; any other state or none holds the full list and
  filters by state in the executor.
- Errors differ by phase: a field missing in a snapshot says "did not load in time"; a held MR
  list still loading after 10 s says "not loaded in 10 s".
- The 256 KB limit counts the result and its errors while building; past it the whole query is
  refused, not truncated (`crates/kernel/src/host/exec.rs:118`).
- Refused before running: fragments, variables, directives, introspection (`{ schema }` returns
  the SDL text), mutations, subscriptions, more than one operation, depth over 8, unknown fields,
  wrong or missing arguments (enums checked against the SDL), a missing or extra selection.
- A `Node` accessor hits `unreachable!` when a resolver row's type and the node it gets disagree.
- `core::host`'s `detached_read` description is written by hand; keep it in line with the SDL.
- `inbox` saves the returned messages as read once the answer is final. Its `report` field identifies
  worker reports. `inbox` and `group` are empty for an identity without `send` or without a session.
- `exec::run` returns the ids of the messages it returned beside the answer and its needs.
- Status reads and assembly use the calling chat's workspace across switches. The worktree flow
  fetches before creating each checkout, so refs may be newer than in the preview.
- Stop clears a pending approval and cancels an active assembly. Completed worktrees stay in
  the session, and a later proposal can retry pending members.
- Session read scope applies to the host tools. Provider file and shell permissions still follow
  the selected mode.

## Tests
- `crates/kernel/src/host/exec.rs` (unit, over a hand-made `Snap`):
  `every_sdl_field_has_a_resolver_and_every_resolver_a_field`,
  `a_query_reads_the_snapshot_and_names_what_was_not_loaded`,
  `what_is_outside_the_subset_or_the_limits_is_refused_by_name` (incl. the 256 KB limit),
  `aliases_stop_the_build_once_past_the_limit`, `the_cookbook_s_queries_pass_the_schema`.
- `crates/kernel/src/host/tests.rs` (GPUI test context, `Sandbox`, the forge fake's GitLab):
  `mrs_load_within_the_wait_or_are_null_with_their_error_never_empty`,
  `a_subject_reads_its_repo_alone_and_its_mr_alone`,
  `a_repo_s_skills_load_within_the_wait_for_the_owner_and_its_subject`,
  `playbooks_use_the_requested_repo_only_when_it_is_in_scope`,
  `docs_route_by_read_when_to_one_section_flag_a_stale_doc_and_write_nothing` and `docs_search_plans_and_decisions_in_a_repo_without_an_index`.
- Run: `cargo test -p detached-kernel host`. Not covered: the 10 s timeout path, sessions' fields.
- `crates/core/src/sessions/tests.rs` covers read-only previews, stale approvals and partial
  completion. `crates/kernel/src/session/tests.rs` covers workspace binding and stopped asks.
  The session chat tests cover separate scratch directories, reopening, checkout trust changes
  and reading a newly assembled checkout before the turn ends (`crates/app/tests/chat.rs`,
  `crates/core/src/sessions/tests.rs`, `crates/core/src/claude/tests.rs`,
  `crates/kernel/src/session/tests.rs`).
- Gate tests in `crates/kernel/src/session/tests.rs` cover scoped dispatch, Stop and the log read.
  `crates/app/tests/chat.rs` checks the completed action and failure summary in the feed.
