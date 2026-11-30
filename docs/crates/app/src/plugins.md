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
- `kernel::plugins::list(cx, ws)` shares the install listing. `kernel::plugins::rows(cx, …)`
  shares a table's rows by workspace, plugin, tab, and checkout.

## Flow

1. Choose Global or the workspace in Settings › Plugins and pick a folder. For commands,
   review the argv and allow the plugin to run code as your account.
2. Open a plugin tab from the rail or action palette. A table reads rows from its source and
   reloads after Refresh or after an action. A destructive action with a manifest confirmation
   shows the filled message and resolved argv first (`crates/app/src/plugins/tab.rs:196`).
3. A TUI starts from the reviewed argv on a [kernel-owned PTY](../../kernel/src/pty.md).
   A local view holds a lease, so disabling the install or closing its tab ends the session.
   A restored local tab starts the command again.
4. With a workspace provider enabled, choose New chat in a worktree from the pane menu
   or the Chats menu. The form preselects the repository and opens a chat after setup succeeds
   (`crates/app/src/chat/list.rs:221`). Chat deletion can open the session cleanup sheet to
   review the worktree folder and teardown.

## Gotchas

- TUI sessions use the supplied environment and never register with the owner socket.
- The same binding can follow different installs across workspace switches. An unavailable
  action reports its id in the status bar.
- A changed install needs review before starting another command. A running TUI keeps its
  session until the plugin is disabled, replaced by a reviewed update, or removed.
- Archived plugin tabs are inert.

## Tests

`crates/app/tests/plugins.rs` exercises folder consent, a confirmed table action, and TUI
keyboard input, teardown, and worktree chat creation. `crates/kernel/src/plugins.rs` tests install listing refresh
and workspace shadowing. Both run through the workspace gate.
