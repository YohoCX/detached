---
checked: 2026-12-25
covers:
  - crates/app/src/repos
  - crates/kernel/src/calls/repos.rs
  - crates/kernel/src/calls/git.rs
---
# crates/app/src/repos

## Purpose

The workspace switcher, the Repositories page, a repository's page with its tabs, the branches popup
and fetch/pull/prune. Every write goes through a named kernel call on the
scope it captured, so local and host workspaces share one path.

## Public API

- `repos::checkout(cx, repo, target)` checks out in the active scope and shows its notice;
  `checkout_in(cx, scope, repo, target)` uses a scope the caller captured.
- `repos::add_folder_menu()` and `repos::add_folder_items(menu)` build the writable / knowledge-base
  folder menu, opening the native picker locally or the host folder sheet on a host.
- `sync::sync_one`, `sync_repos`, `prune` and `pull(scope, repo, expected, cx)` run fetch, pull and prune.
- `branches::open(intent, cx)` opens the branches popup.
- `branch_pick(title, scope, repo, names).open(on_pick, window, cx)` asks for a branch, over a sheet
  too; `.own` puts lines before the branches, `.other` takes what is typed as a tag or a commit,
  `.revision` offers it only once it is checked and says why it cannot be.

## Flow

1. The workspace switcher (`workspace.switch`) groups local workspaces and hosts with link state
   and waiting counts, ending in Connect to a host… (`remote.connect`). A host opens in any link
   state; a sibling workspace on a host switches once its subscription is online.
2. Local folders come from the native picker. The host folder sheet starts in the host's home,
   lists subfolders and takes an absolute host path on Enter.
3. The branches popup lists and edits branches in its captured scope; create and checkout share
   one request. Checkout results become success, warning, refusal and stash notices.
4. Fetch, pull and prune are named writes to the captured workspace. A bulk sync runs at most
   four repos at once, one bulk per scope, and pauses auto-fetch locally (`set_manual_batch`).
5. A session pull sends the status shown for each checkout; the host rechecks it and refuses a
   checkout that changed since.
6. A failure shows a short red toast; a bulk sync keeps one Events entry with per-repo outcomes
   and the full Git output.
7. The Accounts, Repository and Git pages share a model owned by the settings window, capture
   the workspace and repo on open, and reload when that machine's settings revision moves.

## Gotchas

- The system file manager is offered for local paths only; host paths can be copied.
- Recent branches are keyed by machine, workspace and repo path.
- The serving kernel stores and checks forge tokens; appearance, keymap and OS actions stay on
  the client.
- The host chip and link-state strips are drawn in `shell/remote_state.rs`
  ([decision](../../../decisions/2026-11-30-remote-ui.md)).

## Tests

- `crates/app/tests/person/repos.rs`: the list, folders and links, workspaces, fetch and pull of all.
- `crates/app/tests/person/branches.rs`, `accounts.rs`: branches, stashes, accounts of forges.
- `crates/app/tests/person/places.rs`, `person/machines.rs`: the switcher over machines, link states.
- `crates/app/src/repos/sync.rs` unit tests cover the four-wide pool.
- Run: `cargo test -p detached-app --test person repos::`.
