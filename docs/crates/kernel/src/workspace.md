---
checked: 2026-12-02
---
# crates/kernel/src/workspace.rs

## Purpose

`Workspace` is the stable GPUI entity for the window's current workspace. Each local or host
workspace has its own repo entities, session listing and client selection. The dock and navigation
use the same scope to keep their state with the workspace that owns it.

## Public API

- `Workspace::global(cx)`, `Workspace::get(cx)` and `Workspace::observe(cx, f)` access or
  observe the facade.
- `Workspace::scope()` returns the active call route. `scope_in(id)` looks up a captured scope,
  and `local_id()` returns the local backing selection for local jobs.
- `Workspace::project(scope, repos, aliases, sessions, cx)` installs a host listing and route.
- `Workspace::switch_scope(id, cx)` selects a known host projection or starts a local relist.
  `open_scope(scope, cx)` switches to a remote scope even before its first snapshot arrives, and
  `remove_scope(id, cx)` drops a remote scope and returns to local when active.
  `switch(id, cx)` selects a local workspace by ID.
- `Workspace::select_saved_session(scope, id, cx)` selects a saved session in the initiating
  client's workspace. It can wait for the manifest to arrive in the host listing.
- `Workspace::repo(path)` and `repo_in(id, path)` find a repo entity in the active or named scope.
  `Repo::scope()`, `Repo::get_in` and `Repo::update_in` carry that scope across callbacks.
- `invalidate::status_in(cx, id, path)` schedules a status read in its scope.
  `Workspace::project_status(id, path, status, cx)` applies a pushed status.
- `Workspace::show_in_scope(id, session, doc, keep, cx)` selects the document's workspace and
  session before emitting `Shown`. The event carries the original document, scope and session.
- `Settings::entity_in(cx, id)` and `Settings::in_scope(cx, id)` look up the machine's
  settings entity or snapshot. `Settings::project(cx, machine, revision, value)` updates a host.
- `nav::visit`, `nav::step` and `nav::recent` use the active workspace's history.

## Flow

1. The local rescan builds listings on the worker, including backing listings for workspaces
   that are available to remote subscribers. A host projection supplies repo paths, aliases and
   sessions together. Each listing updates its own source.
2. A switch changes the source and emits `Event::Switched` on the existing facade. The client
   keeps the selected session, repo and document in scope-specific `ui_state` keys. Archiving
   a selected session returns that client to Main checkouts. The provision sheet defers opening
   Files on resume so the workspace switch can restore the dock first.
3. Status reads dispatch through the source's named status call and land in that same source.
   A newer invalidation, projection or subscription supersedes an older read. Path-based facade
   events describe the active source. The subscription applies host status failures and removals.
4. The dock restores the scoped layout. Navigation uses a workspace-local history and persists
   recent files in that scope. The selected kernel checks recent paths against checkout boundaries.
   The client keeps the recent list when the host is offline.
5. The title breadcrumb follows the focused tab or the New session page. The full rail selects
   the active chat row when it lists that chat. The New session page selects its draft row until
   the saved session row is available.

## Gotchas

- Repo identity includes machine, workspace and checkout path or alias. Status invalidations
  and live session holds use that identity even when another workspace is visible.
- The local workspace selection, settings snapshot and automatic fetch stay on the local backing
  source during a host switch. Host watch interests travel over the subscription and use the
  host kernel's watcher.
- Host settings revisions are per machine and host boot. A fresh subscription can apply a
  lower revision after the host restarts. Account saves advance the revision even when
  `settings.json` stays the same, so open account pages reload their lists on both machines.
- Existing local workspace, session and dock keys retain their format. The first local listing
  imports the old shared recent-file list into that workspace.

## Tests

`crates/kernel/src/workspace.rs` covers equal paths and IDs across machines, late status results,
projection ordering, subscriptions across switches and the document carried by `Shown`.
`crates/kernel/src/settings.rs` covers independent settings revisions and account and Git edits
over loopback.
`crates/kernel/src/nav.rs` covers history and recent files.
`crates/app/tests/dock.rs` covers separate layouts for equal workspace IDs.
