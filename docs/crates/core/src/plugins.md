---
checked: 2026-12-17
covers:
  - crates/core/src/plugins.rs
  - crates/core/src/plugins/catalog.rs
  - crates/core/src/plugins/mcp.rs
  - crates/core/src/git/worktree.rs
---
# Folder plugin manifests

## Purpose
Core validates and copies owner-selected plugin folders, tracks consent to their files, and
resolves the commands their tabs and worktree recipes run. The UI side is
[app plugins](../../app/src/plugins.md).

## Public API
- `Manifest` — `plugin.toml`: `detached = 1` (`id`, `name`, optional `tabs`, `worktree`, `themes`),
  or `detached = 2` (adds `[mcp]` with `run`, optional `prefix` ≤ 16, `tools`, `always_confirm`,
  `binary.<target>` (`url`, `sha256`, `size`) and `[[secrets]]` with optional `default`).
- `plugins::catalog` — Minisign-verified `plugins.json` catalog (`fetch` with monotonic `serial`
  anti-rollback, stored under `data_dir/plugins/catalog.json`), SHA-256 verified `.tar.gz` archive
  `install`/`update` into a temp dir (entering consent), and `ensure_binary`/`verify_binary` caching
  `[mcp.binary.<target>]` executables under `data_dir/plugin-bins/<sha256>/`.
- `plugins::mcp` — one stdio MCP process per `(scope, id)`, disk-cached `tools/list` under
  `cache_dir/plugin-mcp` keyed by scope, id and plugin hash, 36-char `<prefix>__<tool>` cap, and
  redacted stderr logs.
- `list(state, ws)` — global installs plus the workspace's, with `State` (`Off`, `On`, `Consent`,
  `Broken`) and `shadowed`; `active(state, ws, id)` — the unshadowed install of an id.
- `install(state, from, scope)` copies a folder in the off state; `update` replaces the copy of the
  same id and keeps its entry; `set_on`, `accept` (the listed hash), `remove` (the copy only).
- `provider(state, ws)` — the worktree provider; `Plugin::provider()` / `Provider::load(state)`
  record and reload the one a session used.
- `spec`, `with_spec`, `execute(…, confirmed, cancel)` — resolve and spawn a `Cmd` after the
  consent check; `run(spec, cancel)` collects output; `rows`/`rows_for` parse a tab's source.

## Flow
1. A global install lives in `config/plugins/<id>`, a workspace one in
   `data/workspaces/<ws>/plugins/<id>`; a workspace install shadows the global one of its id.
   On/accepted-hash state is the `plugins` block of `settings.json`.
2. A `[[tabs]]` entry has `id`, `title`, and exactly one of `source` or `tui` (argv). A source
   prints a JSON array of objects shown through `columns` (`[key, label]`); a TUI runs on a PTY
   and has no columns or actions.
3. `[[tabs.actions]]` has `id`, `title`, `run` and optional `confirm`. The selected row fills
   `{key}` in arguments and the confirmation; a missing or non-scalar value refuses the command.
4. `with_spec` rereads the manifest, refuses an install that is off or whose files differ from the
   accepted hash, and resolves argv[0]; `execute` also refuses when the confirmed program or args
   changed since the user confirmed.
5. Worktrees (`git::worktree::select_recipe`): the repo's own accepted recipe wins; otherwise the
   first provider by id in the workspace, then among global ones. The session records its
   `Provider` for retries and removal.
6. `[worktree]` has `install` and `teardown` argv, optional `base`, `copies` (ignored files to
   copy) and `removes` (text shown at cleanup). With `profile`, install's stdout must be a JSON
   object of strings, saved as encrypted checkout overrides for that profile.
7. `themes` are paths in the folder; enabled global installs add them to Appearance.

## Gotchas
- Consent covers the copied files only; programs found on PATH can change on their own.
- A plugin with no commands (themes only) is `On` without consent.
- A program is a bare name resolved on PATH's absolute entries, or a file inside the plugin folder;
  never a placeholder. Commands get the login environment with every `DETACHED_*` removed.
- A substituted value at the start of an argument may not look like an option unless a literal
  `--` came earlier.
- Source output and the copied folder are capped at 8 MB.
- A provider that is off or needs review stops the operation with its name. A failed provider
  teardown keeps the checkout, even with force.
- Ids are `a-z`, `0-9`, `-`, at most 40; the folder must be named by the id.
- `[mcp] run` expands `{plugin_dir}` in args, may name `{binary}` when `[mcp.binary.<target>]` is
  set (downloaded on first use and SHA-256 verified before every spawn), runs with the plugin folder
  as `cwd`, requires pinned versions for `uvx` (`==<version>`) and `npx` (`@<version>`), and
  receives scoped secrets from `plugin:global:<id>` / `plugin:ws:<ws>:<id>` (redacted from its
  stderr log and deleted on remove).

## Tests
- `crates/core/src/plugins.rs`: manifest parsing, install/update/remove, scopes and shadowing,
  consent (`a_command_runs_only_while_its_files_are_the_accepted_ones`), argv filling, PATH and env.
- `crates/core/src/sessions/tests.rs`: `mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal`.
- Run: `cargo test -p detached-core plugins`.
