---
checked: 2026-12-07
covers:
  - crates/app/src/plugins
  - crates/kernel/src/plugins.rs
  - crates/app/src/terminal/session.rs
---
# Plugin tabs and Settings

## Purpose

Settings › Plugins installs folder plugins. The rail and action palette open their table and TUI
tabs with the session's checkout as the command folder.

## Public API

- `plugins::register(cx)` registers the `plugin` document kind and the Settings page.
- `register_tabs(plugins, cx)` registers `plugin.<id>.<tab>` and global `plugin.<id>.<action>` actions for enabled, unshadowed installs.
- `kernel::plugins::list(cx, scope)` is the shared install listing of a machine and workspace;
  `rows(cx, scope, tab, poll)` a table's rows (with optional `Policy::poll`); `init(cx)` runs
  in-process `[[schedules]]` for enabled plugins and stops plugin MCP servers on quit.
- `Scope::edit_plugin`, `preview_plugin_action`, `run_plugin_action`,
  `preview_global_plugin_action`, `run_global_plugin_action` and `open_plugin_tui` run on the
  captured scope's machine.
- `terminal::session::start_plugin` starts a local TUI on a kernel PTY.

## Flow

1. In Settings › Plugins pick Global or the workspace; a host workspace takes an absolute host
   path. The user reviews the argv and allows the plugin to run code as their account.
2. A tab's folder is the bound repo, else the workspace's first folder, else (locally) home.
3. A table reads rows from its source and reloads on Refresh, after an action, or on its
   `poll_secs` interval while the tab is visible. Optional `detail` docks a right-hand
   `render::Markdown` pane for the selected row; optional `url` adds an Open in browser button,
   a `plugin.<id>.<tab>.open-in-browser` action, and Enter-to-open for `http(s)` URLs. A
   destructive action with a manifest confirmation shows the filled message and resolved argv
   first; running it rechecks the install and argv on the same machine.
4. `[[schedules]]` run in-process on GPUI timers while Detached or `--host-service` is open,
   non-overlapping, tracked in Activity ops, delivering `{"notice": …}` stdout as Activity notices
   and cancelling when the plugin is disabled, changed, removed or Detached quits.
5. A TUI starts from the reviewed argv on a [kernel-owned PTY](../../kernel/src/pty.md). A local
   view holds it, so disabling the install or closing the tab ends it; a restored tab starts the
   command again. The host keeps a remote TUI across link drops and the client reattaches.
6. A workspace provider plugin enables New chat in a worktree (pane and Chats menus): the
   form preselects the repo and opens the chat once setup succeeds (`sessions::provision::new_chat`).

## Gotchas

- TUIs get the supplied environment only, not the owner socket's display env.
- One binding can follow different installs across workspace switches; an unavailable action
  reports its id in the status bar.
- A changed install needs review before its next command; a running TUI lives until the plugin
  is disabled, replaced by a reviewed update or removed.
- Archived plugin tabs are inert. Open folder exists only for local installs.

## Tests

- `crates/app/tests/plugins.rs`: confirmed table action, table markdown detail pane, Open in browser
  and visibility-gated polling, TUI input and disable, worktree chat provisioning, a host install
  read, action and TUI.
- `crates/kernel/src/plugins.rs`: listing refresh with workspace shadowing, host argv recheck and
  PTY stop on disable, non-overlapping schedules with notices, workspace scope/cwd tracking, and
  quit shutdown waiting for running children.
- Run: `make ui-test t=plugins`, `cargo test -p detached-kernel plugins`.
