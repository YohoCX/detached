---
checked: 2026-12-07
covers:
  - crates/kernel/src/sharing.rs
  - crates/app/src/settings/sharing.rs
---
# crates/kernel/src/sharing.rs

## Purpose

Back the Sharing settings page: read a repository's agent store and edit store items and Council
settings on the selected machine's kernel.

## Public API

- `get(cx, scope, repo)` is the scoped `Resource<Sharing>` (`sharing:<repo>`), reloaded on status.
- `Sharing`: the local store path, remote names, per-kind default scopes and store items.
- `SharingEdit`: a `RepoEdit`, a `TrustEdit` on a `TrustTarget` (repo path or workspace name),
  branch removal, commit identities, Council limits (`cap`, `stall`, `tool`) or `Revoke(path)`.
- `RepoEdit`: set a kind's default scope, accept an item, or move it between scopes.

## Flow

1. The page reads Council settings (`marks::BLOCK`) from the selected machine's `Settings`
   snapshot and the repository data through `get`.
2. `Scope::read_sharing` runs `read` on the serving kernel: `RepoStore` items of every `Kind`,
   remotes and defaults.
3. `Scope::edit_sharing` runs `edit` on a worker. Repo edits go to `RepoStore` and invalidate the
   repo's status on the serving kernel, which reloads the resource. Other edits go through
   `marks::change` into the settings block and reach the page through the settings snapshot.

## Gotchas

- Linked worktrees share the Git common directory's local store and defaults; each checkout has
  its own shared folder.
- Accept and Move send the item as displayed; the serving kernel rechecks its path and hash and
  fails with "Item changed", so an item edited after review needs a new review.
- `AddIdentity` accepts only a single-`@` address without whitespace.

## Tests

- `crates/kernel/src/sharing.rs`: `sharing_edits_use_the_host_store_and_recheck_the_item` (loopback
  reads and writes, linked worktree defaults, stale acceptance, settings projection).
- `crates/app/tests/sharing.rs`: `the_sharing_page_handles_no_repository`,
  `sharing_defaults_and_item_moves_follow_the_repo_and_its_linked_worktree`,
  `a_foreign_local_item_asks_once_and_shared_edits_ask_again`,
  `sharing_an_item_moves_it_in_the_host_checkout`.
- Run: `make check`, or `make ui-test t=sharing`.
