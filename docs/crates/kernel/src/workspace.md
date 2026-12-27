---
checked: 2026-12-07
covers:
  - crates/kernel/src/workspace.rs
  - crates/kernel/src/repo.rs
  - crates/kernel/src/settings.rs
  - crates/kernel/src/nav.rs
  - crates/app/src/dock
---
# crates/kernel/src/workspace.rs

## Purpose

`Workspace` is the one stable entity for the window's current workspace. Behind it, each local or
host workspace (a `ScopeId`) has its own source: repo entities, session listing and selection. The
dock and navigation key their state by the same scope.

## Public API

- `Workspace::global`, `get`, `observe`; `scope()` is the active route, `scope_in(id)` a known one,
  `local_id()` the local backing source.
- `project(scope, repos, aliases, sessions, cx)` installs a host listing; `switch_scope(id)`,
  `open_scope(scope)` (before the first snapshot) and `remove_scope(id)` move between machines.
- `switch(id)` picks a local workspace; `switch_session`, `select_saved_session(scope, id)` pick a
  session, the latter waiting for its manifest to reach the listing.
- `repo(path)` / `repo_in(id, path)` find a `Repo`; `Repo::scope`, `get_in`, `update_in` keep the scope.
- `project_status(id, path, status)` applies a pushed status; `invalidate::status_in(cx, scope, repo)`
  schedules a read.
- `show_in_scope(id, session, doc, keep)` selects workspace and session, then emits `Event::Shown`
  with the original doc, scope and session.
- Events: `Shown`, `Status(path)`, `Changed(path)`, `Switched`, `SessionChanged`, `SessionGone` (the mission in front
  ended, whoever ended it), `Raised`, `Homeless`.
- `Settings::entity_in`, `in_scope` read a machine's settings; `Settings::project` applies a host's.
  A view that loads anew by a setting listens with `Settings::observe_shown`: it hears those of the machine the
  window shows, which `Settings::global` does not.
- `nav::visit`, `step`, `recent` use the active scope's history and recent files.

## Flow

1. The local rescan lists every workspace on a worker, including backing listings that remote
   subscribers use. A host projection brings paths, aliases and sessions together; each listing
   updates only its own source.
2. A switch changes the active source and emits `Switched` on the same entity. Selected session,
   repo and document persist in scope-keyed `ui_state`. A removed session falls back to Main.
3. Status reads go through the source's scope and land in that source; a newer invalidation,
   projection or subscription supersedes an older read. Path events describe the active source.
4. The dock restores the scope's layout. Navigation keeps per-scope history and persists recent
   files per scope; the serving kernel checks recent paths against checkout boundaries, and the
   client keeps the list while the host is offline.

## Gotchas

- Repo identity is machine, workspace and checkout path or alias: equal paths or workspace ids on
  two machines never share state, invalidations or session holds.
- The local selection, settings snapshot and auto-fetch stay on the local source during a host
  switch. Host watch interests travel over the subscription to the host's watcher.
- Host settings revisions are per machine and host boot: a fresh subscription after a host restart
  may apply a lower revision. Account saves bump the revision without changing `settings.json`, so
  open account pages reload on both machines.
- `nav::migrate` moves the old unscoped recent-file list into the first local scope once.

## Tests

- `crates/kernel/src/workspace.rs`: `a_host_with_equal_ids_has_its_own_selection_and_late_status`,
  `a_new_projection_supersedes_an_in_flight_status`,
  `a_show_event_keeps_its_doc_when_the_dock_changes_the_shown_tab`,
  `open_scope_switches_before_projection_and_remove_scope_returns_to_local`, and listing/status cases.
- `crates/kernel/src/settings.rs`: `equal_settings_revisions_are_independent_on_each_machine`,
  `host_account_and_git_edits_revise_only_the_serving_settings`.
- `crates/kernel/src/nav.rs`: history, recent files, `switches_keep_each_machines_history_and_recent_files`.
- `crates/app/tests/person/tabs.rs`: `each_workspace_has_its_own_tabs_and_terminals`.
- Run: `make check`, or `cargo test -p detached-kernel workspace`.
