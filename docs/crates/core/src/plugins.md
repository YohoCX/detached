---
covers:
  - crates/core/src/plugins.rs
  - crates/core/src/git/worktree.rs
---
# Folder plugin manifests

## Purpose

Core validates and copies owner-selected plugins, checks their consent, and resolves the
commands their tabs and worktree recipes may run.

## Public API

- `Manifest` describes `detached = 1`, the plugin id and name, and optional contributions.
- `list(state, ws)` lists global installs and the given workspace's installs with their state.
- `install(state, from, scope)` copies a plugin in the off state. `update(state, plugin, from)`
  replaces the copy for the same id and keeps its settings entry.
- `set_on(state, plugin, on)`, `accept(state, plugin)`, and `remove(state, plugin)` manage
  activation, consent to the listed hash, and the installed copy.
- `active(state, ws, id)` resolves the install in a workspace. `provider(state, ws)` selects
  a worktree recipe. `Provider::load(state)` checks the provider recorded by a session.
- `spec(state, plugin, cmd, cwd)` resolves argv and a filtered environment. `run(spec, cancel)`
  captures its output. `execute` and `with_spec` check consent through spawn; `execute` refuses a
  confirmed command whose program or arguments changed. `rows(state, ws, id, tab, cwd, cancel)`
  parses a table's output; `rows_for` does the same for an already resolved `Plugin`.

## Flow

1. Install a folder containing `plugin.toml`. Its copy lives in `config/plugins/<id>` for a global
   install or in `data/workspaces/<ws>/plugins/<id>` for a workspace install. A workspace's
   install shadows a global install with the same id.
2. A `[[tabs]]` entry needs `id`, `title`, and either `source` or `tui` as an argv array.
   A source prints an array of JSON objects. Its `columns` hold `[key, label]` pairs. A TUI
   command runs interactively on a PTY.
3. Each `[[tabs.actions]]` has `id`, `title`, `run`, and optional `confirm` text. The table's
   selected row fills `{key}` in arguments and the confirmation. A missing or nonscalar
   value refuses the command. An argument starting with a substituted option needs a
   preceding literal `--`.
4. A session uses the repository's own recipe when present. It otherwise chooses the first
   provider by id within the workspace, then by id among global providers. Mission assembly
   previews the provider's install for approval. The session records the provider's scope and
   id for provisioning retries and removal.
5. `[worktree]` declares the `install` and `teardown` argv, optional `base`, ignored `copies`,
   and optional `removes` text shown in cleanup. With `profile`, install stdout is a JSON
   object of string variables saved as encrypted checkout overrides for that profile.
6. `themes` lists paths relative to the plugin folder. Enabled global installs contribute
   those files to Appearance after user and bundled themes.

## Gotchas

- Consent covers the copied files at their accepted hash. Programs on the login PATH can
  change independently. Each command checks consent against the installed files again
  (`crates/core/src/plugins.rs:420`).
- Programs are absolute entries resolved from the login PATH or relative files in the installed
  plugin. They inherit the login environment with `DETACHED_*` removed.
- A selected provider that is off or needs review stops the operation with its name. A failed
  provider teardown keeps the checkout, including when forcing Git to remove ignored files.
- Private plugins are installed into a workspace from their own folder. Their tables and
  recipes are defined by that install.

## Tests

Core tests in `crates/core/src/plugins.rs` cover manifest parsing, scopes, consent, argv expansion,
and command execution. `crates/core/src/sessions/tests.rs` covers provider precedence, mission
assembly approval, setup, encrypted overrides, and teardown. Both run through the workspace gate.
