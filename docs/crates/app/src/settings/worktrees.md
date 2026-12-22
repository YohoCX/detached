---
checked: 2026-12-07
---
# crates/app/src/settings/worktrees.rs

## Purpose

New worktrees in a repository's settings: create and remove linked worktrees of the checkout,
showing the recipe that runs and whether it is trusted.

## Public API

- `worktrees::page(window, cx)` builds the page for the active workspace.

## Flow

1. The page follows the workspace's scope and checkout; a resource reloaded on the repo's status
   reads the recipe's path and trust.
2. Create and Remove call `Scope::edit_worktree`; the serving kernel runs the git op and rescans
   the workspace listings, even after a failure.
3. A refused Remove offers Remove anyway, whose confirm forces removal. The branch stays.

## Gotchas

- A workspace or checkout change clears error and confirmation; a late result is dropped.
- A cancelled op or an unconfirmed outcome shows an error without Remove anyway. A cancelled
  recipe can leave a partly created worktree.

## Tests

`crates/app/tests/worktrees.rs`: recipe create and remove, same-named repos in two workspaces, and
a host recipe whose teardown the title bar cancels. Run `make ui-test t=worktrees`.
