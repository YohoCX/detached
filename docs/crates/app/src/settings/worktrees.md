---
checked: 2026-12-02
---
# crates/app/src/settings/worktrees.rs

## Purpose

Manage linked worktrees for the selected checkout and show the recipe used to create or remove them.

## Public API

- `worktrees::page(window, cx)` — builds the Worktrees settings page for the active workspace.

## Flow

1. The page follows the selected workspace and checkout. A scoped resource reads the recipe's path
   and trust status.
2. Create and Remove call `Scope::edit_worktree`. The serving kernel runs the Git operation and
   rescans the workspace listings.
3. A refused removal can offer Remove anyway. Confirming it sends a forced removal of the same
   path. Git keeps the worktree's branch.

## Gotchas

- A workspace or checkout change clears the confirmation. An unknown write outcome is shown on the
  page without offering a forced removal.
- A cancelled recipe can leave a partially created worktree. The host's rescan applies the listing
  even when the operation returns an error.

## Tests

`crates/app/tests/worktrees.rs` covers recipe execution, removal and distinct repository roots.
Its loopback case cancels a running host teardown from the status bar, then removes the worktree.
