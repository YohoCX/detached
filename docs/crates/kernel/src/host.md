---
checked: 2026-12-17
covers:
  - crates/kernel/src/host.rs
  - crates/kernel/src/host
  - crates/kernel/src/workset/assembly.rs
---
# kernel::host

## Purpose
The host tools behind an agent: who asks (`Identity`), `detached_read` queries over
`host/schema.graphql`, and the checks on `detached_act` (`Identity::may`), including session
assembly and `gate`. The session's tools and `detached-cli q` share this path; `core::host` wraps it for MCP.

## Public API
- `Identity { subject, can, council, session, workset, repos, repo, plugin_skills, plugins }` — the caller's subject,
  allowed acts, Council corner (`Scope`), session id (inbox, group), named session, repo scope, chat repo,
  plugin-skill gate (`allows_plugin_skills()` requires `plugin_skills` and neither subject nor council) and plugin access.
- `Identity::repos_in(scope, cx)` — the repos visible to `self` in `scope`, falling back to `workspace.repos_in(scope)`.
- `Identity::owner()` — the workspace, no acts. `subject(repo, mr)` — that repo and MR alone; may
  `report_finding`, `report_verdict`, `done` (verifier and untrusted sessions).
- `Identity::of(kind, repo)` — a chat may `proc`, `define`, `gate`, `send`, `watch`, `council`, `title`, `tracker`, `jira`, `forge`.
  `participant(repo, scope, can)` for Council seats; `fix()` (`proc`, `gate`, `send`, `watch`, `title`) for workers.
- `Identity::may(&Act)` — `Err("This session cannot <name>.")` unless allowed; also checks a
  verifier's finding and report payloads, and refuses `council`, `tracker`, `jira` and `forge` to any subject (and `forge` to any Council participant).
- `query(cx, who, query)` — `{data, errors?}`, or `Err` when the query is refused.
- `workset::assembly::start` (crate) — the `assemble` act; an empty repo list returns the workspace's repos.

## Flow
1. `query` takes a `Snap` on the main thread, cut to `who`: repos (with `readOnly`), `knowledge`
   (the workspace's read-only knowledge base repos), current repo (`workspace.current_in`
   for `owner`, the chat's sole repo for single-repo agent chats, `null` in multi-repo chats), statuses as
   loaded, sessions, inbox, group and Councils (with `repo` and `councils(repo)` filter); no MRs, skills, docs or processes yet.
2. `exec::run` on the pool parses, `check`s against the SDL, then `object` walks the selection
   through `RESOLVERS` (including `playbooks(repo)` and `playbook(name, repo)` — with plugin
   playbooks visible only when `who.allows_plugin_skills()` and plugin access hold,
   `trackerIssue(key, tracker)` with `transitions`, `trackerSearch(query, tracker, limit)`,
   and `trackerProjects` with `issueTypes`, plus `jiraIssue`/`jiraSearch`/`jiraProjects` aliases via `detached_core::tracker`,
   `externalDocs(query, provider, limit)` / `externalDoc(provider, id)` via `detached_core::ext_docs`
   (returning empty/null for Council participants, untrusted, verifier, draft and step roles),
   `usage(period, groupBy)` via `detached_core::usage`,
   and forge reads `Repo.mr(number)`, `Repo.issue(number)`, `Repo.pipelines(all)`, `MergeRequest.threads`/
   `pipelines`/`diff`, `Pipeline.jobs`, and `Job.log(tail, page)` via `detached_core::forge`). A field lacking data records a `Need` and is `null` with an error.
3. With needs, `hold` takes one `Interest` per distinct need (`forge::mrs` open or all,
   `skills::get` per repo or workspace for `Need::SessionSkills`, `docs::get`, `proc::definitions`)
   and triggers `invalidate::status_in` once per repo for `Need::Status`, polling every `FRAME`
   until `ready` or 10 s.
4. A second snapshot reads the held resources and the query runs again; its needs are ignored.
5. Inbox messages the answer returned are marked read once it is final.
6. Named sessions (set in `session.rs`): their chats add `assemble`, `work`, `loop`, `resume_loop`, `stop_loop`;
   the mission's chat is offered `track`, `name` and `finish` in place of `work` and `loop`. Workers get `fix()`, the
   workers of tasks and plan steps only `proc`, `report_step` and `ask_lead`.
   `finish` queues a `kernel::finish::Proposal`; the app opens the Finish work form from it, and the
   call answers `finished` once the owner's Finish has begun (the agent waits on it, so it must be free
   before its own stop), or a decline once the form closes without that
   (also in Auto and Full). A proposal waits in the queue, with a chat note and an Activity notice,
   while its workspace is not the open one, and opens when it is; one whose session ended is dropped.
   Without a window (headless host) it is refused at once with an error, not a decline. The form starts
   empty fields from `finish::draft` (the mission's goal and open tasks) through `Scope::finish_draft`.
7. Assembly: `preview_assembly` validates and plans worktrees on the pool; the card goes through
   `Session::ask_action`; `assemble` rechecks the plan under the sessions lock, journals pending
   members, provisions them as managed worktrees, then publishes the session and rescans.
   When the approved worktrees are ready, the host reopens the conversation on the updated checkout
   scope and asks the conductor to continue once. A queued user message takes priority.
8. `gate` runs the checkout's check on the pool and returns `passed`, `exitCode`, `summary`,
   `logPath` and a `logQuery` for `repo.gateLog`, whose `nextOffset` pages a long log.
9. `tracker` / `jira` (`kernel::jira::act`) resolves the owning tracker (workspace plugin > global plugin > Jira),
   validates the issue/transition up front, confirms through `Session::ask_action` (skipped in Auto/Full), applies the write on the pool,
   invalidates `On::Jira` and `On::JiraIssue(key)`, and returns `{"key", "status"}`.

### Session chats
A named session's chat runs in a scratch dir `data/workspaces/<ws>/sessions/<session>/chats/<chat>`;
`sessions::chat_repos` resolves its checkouts, refreshed from the manifest on each host call, so a
worktree assembled mid-turn is readable at once. Trusted checkouts are passed as extra dirs (Claude
`--add-dir`, Codex writable roots, ACP additional directories); turn boundaries recheck membership
and trust. All roles' read tool points at the cookbook; the session's own chat also at the
mission playbooks ([playbooks](../../core/src/playbooks.md)).

### Adding a field
- Add it to `schema.graphql` and a row to `RESOLVERS` (type, field); a test fails on either alone.
- A resolver gets `(&Ctx, Node, args)` and returns an `Out`; an object type needs a `Node` variant.
- Kernel data goes into `RepoSnap`/`SessionSnap`/`Snap` in `snapshot`. Data a `Resource` loads
  needs a `Need`, a `Held` entry in `hold`, its check in `ready` and its read in `snapshot`.
- Scope is applied in `snapshot`, never in resolvers.

## Gotchas
- The executor reads only `Snap` and its git and repo store handles, never entities.
- A subject's MRs are cut to `s.mr == Some(number)`: `subject(repo, None)` sees `[]`.
- `repo(path)` outside the scope is `null` without an error; `playbook(repo:)` outside it errors.
- `mrs(state: OPENED)` holds the open list; any other state holds the full list and filters.
- A field missing from the first snapshot says "did not load in time"; a held MR list still
  loading after 10 s says "not loaded in 10 s".
- Past 256 KB (result plus errors) the whole query is refused, not truncated.
- Refused before running: fragments, variables, directives, introspection (`{ schema }` returns the
  SDL), mutations, subscriptions, several operations, depth over 8, unknown fields or arguments.
- A resolver row whose type disagrees with its node hits `unreachable!`.
- `core::host`'s tool descriptions are hand-written; keep them in line with the SDL.
- Subjects cannot read gate logs. `inbox` and `group` are empty without a session or `send`.
- The worktree flow fetches before creating each checkout, so refs may be newer than the preview.
  Stop clears a pending approval and cancels assembly; finished worktrees stay.
  Automatic continuation requires a successful assembly whose approved paths account for the
  entire checkout and trust change.
- Read scope binds the host tools only; provider file and shell access follow the chat's mode.
  `detached_act` refuses write/execution actions (`proc`, `define`, `gate`, `council`, `assemble`,
  `work`, `loop`, `mission`, `forge`) targeting read-only knowledge base repositories.
  `ask_action` allows at once in Auto or Full mode
  ([decision](../../../decisions/2026-12-03-agents-in-auto-mode.md)); `forge` `approve` and `merge`
  always wait via `ask_user` ([decision](../../../decisions/2026-12-17-agent-forge.md)).
  The [mission decision](../../../decisions/2026-12-09-conductor-scope.md) adds a separate
  owner approval for the brief and exact assignments.

## Tests
- `crates/kernel/src/host/exec.rs`: `every_sdl_field_has_a_resolver_and_every_resolver_a_field`,
  `a_query_reads_the_snapshot_and_names_what_was_not_loaded`, `what_is_outside_the_subset_or_the_limits_is_refused_by_name`,
  `aliases_stop_the_build_once_past_the_limit`, `the_cookbook_s_queries_pass_the_schema`, `a_queue_over_256_kib_fits_in_inbox_pages`.
- `crates/kernel/src/host/tests.rs`: `mrs_load_within_the_wait_or_are_null_with_their_error_never_empty`,
  `a_subject_reads_its_repo_alone_and_its_mr_alone`, skills, playbooks, docs, inbox paging,
  `only_a_chat_may_start_a_council`.
- Assembly and session chats: `crates/core/src/sessions/tests.rs`, `crates/kernel/src/session/tests.rs`,
  `crates/app/tests/chat.rs`; gate dispatch, Stop and log read in `crates/kernel/src/session/tests.rs`.
- Run: `cargo test -p detached-kernel host`. Not covered: the 10 s timeout path.
