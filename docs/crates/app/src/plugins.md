---
checked: 2026-12-17
covers:
  - crates/app/src/plugins
  - crates/kernel/src/plugins.rs
  - crates/app/src/terminal/session.rs
---
# Plugin tabs and Settings

## Purpose

Settings › Installed manages plugins, their secrets, settings, tests, and logs; Settings › Catalog
adds them from the signed catalog, a folder, a Git URL, or a folder a plugin is being written in. The rail and command palette open table, TUI,
log, and external-doc tabs and run global actions.

## Public API

- `plugins::register(cx)` registers the `plugin` and `external-doc` document kinds and the Installed
  and Catalog Settings pages.
- `register_tabs(plugins, cx)` registers `plugin.<id>.<tab>` and global `plugin.<id>.<action>`
  actions for enabled, unshadowed installs.
- `kernel::plugins::list(cx, scope)` is the shared install listing of a machine and workspace;
  `rows(cx, scope, tab, poll)` loads a table's rows (with optional `Policy::poll`); `log(cx, …)`
  loads the plugin's ring log; `init(cx)` runs in-process `[[schedules]]` for enabled plugins,
  watches dev-mode folders for reload, and stops plugin daemons on quit.
- `Scope::edit_plugin` (`Add`, `AddGit`, `AddDev`, `Update`, `UpdateGit`, `InstallCatalog`,
  `UpdateCatalog`, `Enable`, `Remove`, `Approve`, `SetSetting`), `check_plugin_update`,
  `test_plugin_mcp`, `preview_plugin_action`, `run_plugin_action`, `preview_global_plugin_action`,
  `run_global_plugin_action`, and `open_plugin_tui` run on the captured scope's machine.
- `terminal::session::start_plugin` starts a local TUI on a kernel PTY.
- `log_tab::view` renders a following read-only view of a plugin's redacted ring log; `ext_doc::Docs`
  renders `[docs]` provider pages as read-only Markdown tabs with a chat prompt-chip attach action.

## Flow

1. Settings › Catalog says which workspace a plugin is for and adds it: from the signed catalog
   (**Browse**), a folder (a host workspace takes an absolute host path), a pinned Git ref, or a
   folder read in memory and again on each save (`detached-cli plugin dev <dir>` does the same).
   Settings › Installed then shows one row a plugin with its state; **Allow** lists commands,
   `[mcp.binary]` URLs, and `[[hooks]]` (or skills and playbooks when it runs nothing) before
   consent, and again when an update runs something new. **More** opens its secrets, `[[settings]]`,
   **Test** (live MCP `tools/list`), **Logs** (the following ring-log tab) and Remove.
2. A tab's folder is the bound repo, else the workspace's first folder, else (locally) home.
3. A table reads rows from its source and reloads on Refresh, after an action, or on its
   `poll_secs` interval while the tab is visible. Optional `detail` docks a right-hand
   `kit::markdown` pane for the selected row; optional `url` adds an Open in browser button,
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
  reports its id in the title bar.
- A changed install needs review before its next command; a running TUI lives until the plugin
  is disabled, replaced by a reviewed update or removed.
- Archived plugin tabs are inert. Open folder exists only for local installs.

## Tests

- `crates/app/tests/plugins.rs`: confirmed table action, table markdown detail pane, Open in browser
  and visibility-gated polling, TUI input and disable, worktree chat provisioning, host install
  read/action/TUI, secrets & MCP Test, global palette actions, Add from Git + update, hooks & logs
  tab, dev-mode badge, signed catalog browse/install/update, external docs palette + chat chip,
  chat composer plugin toggle, and plugin settings persistence.
- `crates/kernel/src/plugins.rs`: listing refresh with workspace shadowing, host argv recheck and
  PTY stop on disable, non-overlapping schedules with notices, workspace scope/cwd tracking, and
  quit shutdown waiting for running children.
- Run: `make ui-test t=plugins`, `cargo test -p detached-kernel plugins`.
