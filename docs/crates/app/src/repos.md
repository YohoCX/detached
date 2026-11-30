# crates/app/src/repos

## Purpose

The workspace switcher and Repositories sidebar manage workspace membership. The branches popup
and `checkout` use the same named kernel calls for local and host checkouts.

## Public API

- `repos::checkout(cx, repo, target)` — checks out a target in the active scope and publishes its notice.
- `repos::checkout_in(cx, scope, repo, target)` — uses a scope captured by the caller.
- `repos::add_folders(window, cx)` — opens the folder picker for the active scope.

## Flow

1. Workspace edits capture a route. The sidebar reads the corresponding settings and repository
   projections. The workspace popup selects a sibling host workspace when its subscription is online.
2. Adding local folders uses the native picker. A host folder sheet starts at the host's home
   directory, lists subfolders, and accepts an absolute host path on Enter.
3. The branches popup lists and edits branches through its captured scope. Create and checkout share
   one request. Checkout results feed the original success, warning, refusal and stash notices.
4. Fetch, pull and prune send named writes to the captured workspace. A bulk sync runs up to four
   repositories at once and updates their outcomes in that workspace. Session pull sends the status
   shown for each checkout so the host can recheck it before applying the pull.
5. The Accounts, Repository and Git pages share a model owned by the settings dialog's window.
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
The settings case saves and edits an account from both windows, checks the host token against the
fake forge, and sees a Git setting from the home window reach the remote window.
