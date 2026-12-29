---
checked: 2026-12-07
covers:
  - crates/core/src/git/worktree.rs
---
# core::git::worktree

## Purpose
Creates and removes managed linked worktrees with hooks off, in the place and with the recipe
of [write-managed-worktrees](../../../../decisions/2026-11-12-write-managed-worktrees.md).
Callers: `core::api` (the Worktrees tab of a repository's page, [worktrees.md](../../../app/src/settings/worktrees.md)),
`sessions::provision` ([sessions.md](../sessions.md)), Council's Fix, and `hookless`/`sha` for
pinned trees and acceptance. A plugin provider's recipe, its consent and `profile` output:
[plugins.md](../plugins.md). Git runs through [runner](../git.md).

## Public API
- `root(data, main, folder)`: `<folder>/worktrees/<repo below folder>`, or
  `<data>/worktrees/<name>-<hash8>` when the folder is the repo.
- `linked(env, repo)`: `git worktree list --porcelain -z` without the main; crate `all_linked`
  keeps it.
- `add_linked(state, repos, excluded)`: adds linked worktrees discovery missed, sets
  `worktree_of`, names one under its main's root by its path there.
- `recipe(state, repo)`: the repo store's accepted `worktree.toml` (`RECIPE`), else an empty
  `Recipe`; an error while it is not accepted. `Recipe`: `base`, `copies`, `install`, `teardown`.
- `preview(…)` → `Preview { path, decision, recipe, bases, new_branch }`; `check_branch`.
- `create(state, repo, main, folder, branch, base, cancel, progress)` → the new path.
- `cleanup(state, repo, path)` → `Cleanup` (changes, untracked, ignored, ignored_repos, submodules,
  locked, detached, teardown, `edited`: copies that are not as in the checkout); `clean()`; `goes()`
  names what git ignores there.
- `remove(state, repo, path, force, expected, cancel, progress)`; the branch stays.
- `cancelled(cancel)`: the `Error::Cancelled` check other modules reuse.
- Crate: `prepare`, `add`, `finish` with `Steps` (the session's record hook), `generation` /
  `bind_generation`, `hookless`, `sha`, `select_recipe`, `saved_recipe`.

## Flow
1. `prepare`: `check-ref-format --branch` must echo the name back; the path is
   `root/branch`, must not exist, and no symlink may sit between it and the folder or data dir.
2. Copies must be plain relative paths the repo ignores (`check-ignore`), else nothing is made.
3. `add`: `pull::fetch` first; a failure is reported and the refs at hand are used.
4. Under `git::locked_common` (checkout lock, then common git dir): a local branch is checked out, else
   `origin/<branch>` tracked, else a new branch from `base`, the recipe's base (`origin/<base>` when it
   exists) or HEAD (`worktree.rs:402`).
5. A session puts what was left in the folder of a gone worktree aside as `<name>.left` (`put_aside`) and
   lets git forget the gone worktree that still holds the branch, unless another mission claims it. A
   session retry (`existing`) removes a prunable registration at the same path first; a locked
   one refuses.
6. `hookless_checkout`: `git -c core.hooksPath=<empty temp dir> worktree add -q … -- <path> <start>`,
   with the account's token when `<start>` keeps files in LFS.
7. `finish` copies each listed file that exists: a regular file inside the checkout, staged in the
   worktree's git dir and published with `persist_noclobber`, so a file already there is kept.
8. Install: a provider's through `plugins::execute`, else the recipe's script through `os::shell`
   with the login env, its lines to `progress`, the last 20 in the error.
9. `create` turns a `finish` error into "<path> is created, but: …": the worktree stays.
10. `cleanup`: the path must be a linked worktree (`.git` is a file, git dir ≠ common dir) of the
    same common dir; it counts changes, untracked and ignored files, `modules/`, `locked`. An
    ignored entry holding a `.git` is an ignored repo: `clean()` refuses it, as removal deletes it.
11. `remove` refuses a different registration (git dir or generation vs `expected`), a detached
    HEAD or a lock always, and anything not `clean()` without `force`. Right before the removal
    `AppState::leaving` ends the shells that stand in it.
12. Teardown runs in the worktree; a failure stops removal unless `force`, and a provider's always.
13. Under the lock it rechecks registration and branch, then runs
    `hookless worktree remove [--force]` from the common dir (`worktree.rs:747`).
14. It clears the worktree's env overrides (`secrets::clear_worktree`) and removes empty parent
    folders up to `worktrees`.

## Gotchas
- Only add and remove run hookless; the fetch before add runs the repo's hooks, as Fetch does.
- `bind_generation` writes a 32-hex `detached-registration` marker in the worktree's git dir once;
  a worktree re-created at the same path gets a new one, so a stale removal is refused.
- Recipe copies are staged as `detached-copy-*` in the worktree's git dir, or beside the worktree
  when that is on another disk; a git dir inside the worktree refuses the copy.
- A copy whose parent in the new branch is a file or symlink "leaves the worktree" and is refused.
- Cancel, and the quit of the app (`AppState::stop_scripts`), kill a recipe script's process group;
  worktree git writes pass `cancel` through `hookless_cancel`/`hookless_checkout` for graceful stop.
- `preview` refuses a branch checked out in another worktree that is there; `add` leaves that check to git.
- `remove` runs git from the common dir: Windows cannot delete a folder that is git's cwd.

## Tests
- `crates/core/src/git/worktree.rs`: `create_copies_installs_and_remove_tears_down_and_keeps_the_branch`,
  `a_cancelled_copy_leaves_no_partial_destination_and_can_be_retried`,
  `hard_interrupted_recipe_staging_is_excluded_from_git`,
  `a_locked_or_submodule_worktree_is_refused_before_its_teardown`,
  `a_copy_under_a_symlink_of_the_new_branch_makes_nothing_outside`,
  `a_copy_the_repo_does_not_ignore_is_refused_before_anything_is_made`,
  `a_branch_with_a_post_checkout_hook_gets_a_worktree_with_nothing_run`,
  `a_shared_recipe_asks_for_trust_before_it_runs`, `a_dirty_worktree_is_not_removed_without_force`,
  `repo_folders_with_one_basename_each_list_their_own_worktrees`.
- `crates/app/tests/person/trees.rs`: `a_worktree_is_made_and_removed_on_the_page_of_its_repository`.
- Run: `cargo test -p detached-core worktree`, `cargo test -p detached-app --test person trees::`.
