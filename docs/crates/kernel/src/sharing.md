---
checked: 2026-12-02
---
# crates/kernel/src/sharing.rs

## Purpose

The Sharing page reads repository store data and edits sharing and Council settings on the
selected kernel.

## Public API

- `get(cx, scope, repo)` returns the repository's scoped sharing resource.
- `Sharing` contains the local store path, remote names, defaults and item metadata.
- `SharingEdit` names repository edits, trust marks, identity and limit changes, and revocations.
- `RepoEdit` sets a default scope, accepts an item or moves it between scopes.
- `TrustTarget` identifies a repository path or workspace name.
- `TrustEdit` sets trust, the own remote or whether to include forks.

## Flow

1. The page reads Council settings and accepted items from the selected machine's settings
   snapshot in `crates/app/src/settings/sharing.rs`.
2. `Scope::read_sharing` resolves the supplied checkout on the serving kernel and lists the
   items and defaults there. The resource reloads on repository status invalidation.
3. `Scope::edit_sharing` applies the edit on a worker. Repository edits invalidate status on
   the serving kernel. Settings edits propagate through the settings snapshot.

## Gotchas

- Linked worktrees share the Git common directory's local store and defaults. Each
  checkout has its own shared folder.
- Item moves and acceptance use the path and hash the page displayed. The serving
  kernel rechecks both, so an item edited after review requires a new review.

## Tests

`crates/kernel/src/sharing.rs` covers loopback reads and writes, linked worktree defaults,
stale acceptance and the settings projection. `crates/app/tests/sharing.rs` covers moving a
host item from the Sharing page.
