---
checked: 2026-12-25
---
# crates/app/src/settings/worktrees.rs

## Purpose

The Worktrees tab of a repository's page, with the recipe that runs and whether it is trusted, and
the one sheet that removes worktrees, whoever asks for it.

## Public API

- `worktrees::tab(repo, window, cx)` builds the tab for one repository of the active workspace.
- `remove_worktrees(trees, …)` asks about worktrees by main checkout and path;
  `remove_worktrees_of(missions, …)` about all that these missions have; `take_out(scope, set,
  repo, …)` about one that leaves its mission, with its worktree or without.
- `remove_member(…)` removes one worktree of a mission without a sheet, as Finish does.
- `Owner`, `worktree_owner(…)`: a mission's, an agent's or made by hand.
- `register_close_shells(cx, …)`: the terminal ends the shells at their prompts in a folder.

## Flow

1. The tab keeps the scope and the repository it was made for; a resource reloaded on the repo's
   status reads the recipe's path and trust.
2. Create calls `Scope::edit_worktree`; the serving kernel runs the git op and rescans the
   workspace listings, even after a failure.
3. The sheet first reads what is lost: `Scope::inspect_worktrees` for a mission,
   `Scope::inspect_worktree` for any other. Those without changes are ticked; one with changes goes
   only by `Remove…` and a second question; a locked or detached one stays.
4. It removes one after another, a mission's through `Change::Remove`, so that the mission knows,
   the others through `WorktreeEdit::Remove`. What failed is read again and stays with the reason.
   The branches stay.

## Gotchas

- A cancelled recipe can leave a partly created worktree.
- A worktree of a mission in another workspace is not known here: the reading is refused with the
  mission's name, and the sheet offers nothing for it.
- A worktree in which a chat, a process or a command works is refused, in the sheet and again by the
  kernel that serves it.
- A host before 0.11.3 cannot tell what is in a worktree outside a mission. The sheet says so and
  asks only for a removal without force, which that host refuses when there are changes.

## Tests

`crates/app/tests/worktrees.rs`: recipe create and remove, same-named repos in two workspaces, and
a host recipe whose teardown the sheet stops, a mission's worktree, a repository that leaves its
mission. `crates/app/tests/repos.rs`, `sessions.rs` and `archive.rs` open the sheet from there. Run `make ui-test t=worktrees`.
