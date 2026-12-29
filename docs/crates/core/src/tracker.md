---
checked: 2026-12-17
covers:
  - crates/core/src/tracker.rs
  - crates/core/src/tracker
  - crates/core/src/plugins/rpc.rs
  - crates/kernel/src/jira.rs
  - crates/kernel/src/calls/jira.rs
  - crates/app/src/jira
---
# core::tracker

## Purpose
Unified issue-tracker contract (`TrackerProvider`) backing the native Issues list, Kanban board,
branch/commit/MR chips, MR-open transition offer, and `detached_read`/`detached_act`. Built-in Jira
(`JiraTracker`) and `[tracker]` plugins (`PluginTracker`) implement the same trait.

## Public API
- `TrackerProvider` — `verify`, `projects`, `issue_types`, `search`, `issue`, `transitions`,
  `boards`, `board`, `transition`, `comment`, `assign`, `create`. Descriptions and comments cross
  the wire as Markdown.
- `TrackerSource` (`Jira { account_id }` | `Plugin { scope, id }`), `TrackerInfo`,
  `TrackerProject`, `IssueDetail`, `SearchPage`, `Board`, `BoardKind`, `BoardColumn`, `Sprint`,
  `BoardData`, `TransitionResult`, `CommentResult`, `AssignResult`, `CreateIssue`, `CreatedIssue`.
- `JiraTracker` — adapts `core::jira` onto `TrackerProvider`.
- `PluginTracker` — speaks `tracker/*` JSON-RPC 2.0 over stdio via `plugins::rpc::Pool`
  (lazy `(Scope, id)` daemon, 30 s call timeout, 8 MB frame cap).
- `sources`, `open`, `resolve_source`, `project_sources`, `all_projects`, `get_issue`,
  `source_for_key`, `source_for_project`, `fallback_columns`.
- Kernel (`kernel::jira`): `Resource` caches for sources (30 s), projects/boards (300 s),
  searches/issues/board data (60 s), and `act` for confirmed `tracker`/`jira` agent actions.

## Flow
1. `sources(state, ws)` lists active trackers in precedence order: workspace `[tracker]` plugins,
   then global `[tracker]` plugins (sorted by id), then configured Jira accounts.
2. `project_sources` maps each project key prefix to the highest-precedence source; branch/commit/MR
   chips match `[A-Z][A-Z0-9_]+-\d+` against that cached prefix map without per-row spawns.
3. `PluginTracker` sends `tracker/{verify,projects,search,issue,boards,board,transition,comment,assign,create}`
   frames to `state.plugin_rpc`, which re-verifies enabled/consented state before spawning or reusing
   the daemon.
4. `detached_read` exposes `trackerProjects`, `trackerIssue`, `trackerSearch` (with `jira*` aliases);
   `detached_act` accepts `tracker` (alias `jira`) and invalidates `On::JiraIssue(key)`.

## Gotchas
- `[tracker]` currently requires its own `run` argv and uses `plugins::rpc::Pool` rather than
  sharing `[mcp]`'s daemon or `[[secrets]]` injection (see [BACKLOG.md](../../../BACKLOG.md)).
- `plugins::rpc::Pool` stops a plugin's daemon on disable, update, setting change, dev reload, or
  remove; a dead daemon is evicted and restarted on the next call without backoff.
- On `board(None, fallback_query)`, `PluginTracker` falls back to `search` grouped into
  `fallback_columns()` (`To Do` / `In Progress` / `Done`).

## Tests
- `crates/core/src/tracker/tests.rs`: `jira_tracker_implements_full_contract_against_forge_fake`,
  `plugin_tracker_implements_full_contract_against_fake_tracker`,
  `prefix_precedence_prefers_workspace_plugin_over_global_plugin_over_jira`.
- `crates/core/src/plugins/rpc.rs`: `concurrent_first_calls_share_one_daemon`,
  `call_fails_immediately_after_pending_is_closed`.
- Run: `cargo test -p detached-core tracker` and `cargo test -p detached-core plugins::rpc`.
