---
covers:
  - crates/app/src/plugins
  - crates/kernel/src/plugins.rs
  - crates/app/src/terminal/session.rs
---
# Plugin tabs and Settings

## Purpose

Settings installs folder plugins. The rail and action palette open their table and TUI tabs
with the current session checkout as their command folder.

## Public API

- `register(cx)` registers the plugin document kind and Settings page.
- `register_tabs(plugins, cx)` registers the workspace's enabled plugin tab actions.
- `kernel::plugins::list(cx, scope)` shares the selected machine and workspace's install listing.
- `kernel::plugins::rows(cx, scope, tab)` shares a table's rows for the install and checkout.
- `Scope::edit_plugin`, `preview_plugin_action`, `run_plugin_action` and `open_plugin_tui`
  dispatch through the captured scope.

## Flow

1. Choose Global or the workspace in Settings › Plugins. In a host workspace, enter an
   absolute path on the host. Review the argv and allow the plugin to run code as your account.
2. Open a plugin tab from the rail or action palette. A table reads rows from its source and
   reloads after Refresh or after an action. A destructive action with a manifest confirmation
   shows the filled message and resolved argv first. Execution rechecks the install and argv
   on the same machine.
3. A TUI starts from the reviewed argv on a [kernel-owned PTY](../../kernel/src/pty.md).
   A local view holds a lease, so disabling the install or closing its tab ends the session.
   A restored local tab starts the command again. The host owns a remote TUI across link
   drops. The client reattaches to the same PTY while the tab stays open.
4. With a workspace provider enabled, choose New chat in a worktree from the pane menu
   or the Chats menu. The form preselects the repository and opens a chat after setup succeeds
   (`crates/app/src/sessions/provision.rs:175`). Chat deletion can open the session cleanup sheet to
   review the worktree folder and teardown.

## Gotchas

- TUI sessions use the supplied environment and never register with the owner socket.
- The same binding can follow different installs across workspace switches. An unavailable
  action reports its id in the status bar.
- A changed install needs review before starting another command. A running TUI keeps its
  session until the plugin is disabled, replaced by a reviewed update, or removed.
- Archived plugin tabs are inert. Open folder is available for local installs.

## Tests

`crates/app/tests/plugins.rs` exercises folder consent, a confirmed action, TUI input and
teardown in local and host workspaces, and local worktree chat creation. Kernel tests in
`crates/kernel/src/plugins.rs` cover install listing refresh, workspace shadowing, host-side
argv validation and PTY ownership. Both run through the workspace gate.
