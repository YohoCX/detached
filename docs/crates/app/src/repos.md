---
checked: 2026-12-02
---
# crates/app/src/repos

## Purpose

The workspace switcher and Repositories sidebar manage workspace membership. The branches popup
and `checkout` use the same named kernel calls for local and host checkouts.

## Public API

- `repos::checkout(cx, repo, target)` — checks out a target in the active scope and publishes its notice.
- `repos::checkout_in(cx, scope, repo, target)` — uses a scope captured by the caller.
- `repos::add_folders(window, cx)` — opens the folder picker for the active scope.

## Flow

1. Workspace edits capture a route. The workspace switcher (`workspace.switch`, `Cmd+Shift+H`) groups
   local workspaces and remote hosts, shows host link state and waiting counts, and ends with
   `Connect to a host…` (`remote.connect`, `Cmd+Shift+C`). Selecting a host opens its scope in any link
   state; selecting a sibling workspace on an online host switches once its subscription is online.
2. Host workspaces show a quiet title bar host chip (`title.host`) linking to Settings › Remote; local
   workspaces show no chip. Direct and relayed paths stay banner-free. Connecting and reconnecting show a
   thin strip under the title bar; down shows last seen, last known work, cached-read browsing, local
   switch and retry; revoked shows the four-word client key fingerprint with Switch, Remove and Pair again.
3. Adding local folders uses the native picker. A host folder sheet starts at the host's home
   directory, lists subfolders, and accepts an absolute host path on Enter.
4. The branches popup lists and edits branches through its captured scope. Create and checkout share
   one request. Checkout results feed the original success, warning, refusal and stash notices.
5. Fetch, pull and prune send named writes to the captured workspace. A bulk sync runs up to four
   repositories at once and updates their outcomes in that workspace. Session pull sends the status
   shown for each checkout so the host can recheck it before applying the pull. A failed sync or
   checkout shows a short reason in a red toast. Bulk sync keeps one failure entry in Events with
   the per-repo outcomes and full Git diagnostics.
6. The Accounts, Repository and Git pages share a model owned by the settings dialog's window.
   They capture the workspace and repository on open. They read the selected machine's account
   list, Git environment and repository pickers again when that machine's settings revision moves.

## Gotchas

- The sidebar offers the system file manager for local folders and repos. Host paths can be copied.
- Recent branches are keyed by machine, workspace and repository path.
- The serving kernel stores and checks forge tokens in its credential store. Appearance, keymap
  and native OS actions continue to use the client.

## Tests

`crates/app/tests/repos.rs` covers the local picker, workspace edits and branch actions. Its loopback
case creates a host workspace, browses a host-only folder, checks out a branch, and observes the notice
and the original client branch. The owner's UI test gate runs the case.
The session pull case changes a host checkout after the prompt and verifies that the host refuses it.
The fetch failure case checks the short toast and the full diagnostic in a single red Event.
The settings case saves and edits an account from both windows, checks the host token against the
fake forge, and sees a Git setting from the home window reach the remote window.
`crates/app/tests/remote_states.rs` covers the grouped switcher, `Cmd+Shift+H` / `Cmd+Shift+C`,
host-only chip, banner-free direct and relayed links, connecting/reconnecting strips, down with
last seen and live work, cached-read browsing, retry, revocation with fingerprint and removal,
remote-off and version mismatch.
