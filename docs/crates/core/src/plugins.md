---
checked: 2026-12-17
covers:
  - crates/core/src/plugins.rs
  - crates/core/src/plugins/git.rs
  - crates/core/src/plugins/log.rs
  - crates/core/src/plugins/catalog.rs
  - crates/core/src/plugins/mcp.rs
  - crates/core/src/plugins/rpc.rs
  - crates/core/src/plugins/check.rs
  - crates/core/src/ext_docs.rs
  - crates/core/src/git/worktree.rs
---
# Folder plugin manifests

## Purpose
Core validates and copies owner-selected plugin folders, tracks consent to their files, and
resolves the commands their tabs and worktree recipes run. The UI side is
[app plugins](../../app/src/plugins.md).

## Public API
- `Manifest` — `plugin.toml`: `detached = 1 | 2`, `id`, `name`, optional `tabs`, `actions`,
  `schedules`, `worktree`, `tracker`, `themes`, `settings` (`[[settings]]`: `key`, `title`,
  `kind = "string" | "bool" | "enum"`, `options`, `default`); `detached = 2` also adds `[mcp]`
  (`run`, optional `prefix` ≤ 16, `tools`, `always_confirm`, `exposure = "direct" | "search"`,
  `binary.<target>` with `url`, `sha256`, `size`), `[docs]` (optional `run` sharing `[mcp]` when
  omitted or matching), `[[secrets]]` (with optional `default`), and `[[hooks]]` (`HOOK_EVENTS`).
- `plugins::git` (re-exported on `plugins`) — `install_git`, `fetch_git`, `check_git_update`,
  `fetch_git_update`, `update_git`, `GitSource`, `GitUpdate`, `ManifestDiff`, `SectionDiff`:
  shallow-fetches a tag, branch, or full SHA (optional `subdir`) with git hooks and submodules off,
  diffs commands/binaries/secrets/hooks/mcp/skills/playbooks on update check, and re-enters consent on update.
- `plugins::rpc` (crate) — line-delimited JSON-RPC 2.0 stdio daemon pool keyed by `(Scope, id)`
  for `[tracker]` plugins (see [core::tracker](tracker.md)).
- `plugins::log` — per-`(scope, id)` 256 KB ring log under `cache_dir/plugins` recording MCP/docs
  stderr, command runs (argv, exit, duration), hook runs, dev reloads and errors with plugin secret
  values redacted.
- `plugins::catalog` — Minisign-verified `plugins.json` catalog (`fetch` with monotonic `serial`
  anti-rollback, stored under `data_dir/plugins/catalog.json`), SHA-256 verified `.tar.gz` archive
  `install`/`update` into a temp dir (entering consent), and `ensure_binary`/`verify_binary` caching
  `[mcp.binary.<target>]` executables under `data_dir/plugin-bins/<sha256>/`.
- `plugins::mcp` — stdio JSON-RPC 2.0 client and process pool keyed by `(scope, id, service)`,
  disk-cached `tools/list` under `cache_dir/plugin-mcp` keyed by scope, id and plugin hash
  (`cached_tools` reads caches without spawning), 36-char `<prefix>__<tool>` cap.
- `PluginFilter` — per-session exclude set or per-worker allowlist narrowing what a session exposes.
- `ext_docs` — what a docs plugin answers (`docs/search {query, limit}`, `docs/get {id}`), kept apart
  from git-backed `core::docs`, backing palette search, read-only tabs, prompt chips and `detached_read`.
- `plugins::check` — headless authoring tools used by `detached-cli` without a window or config dir:
  - `scaffold(parent, id, template)` (`detached-cli plugin new <id> --template <mcp|table>`): writes
    a ready plugin folder (`plugin.toml`, stdlib-only Python script with `{plugin_dir}`, `README.md`).
    Currently supports `mcp` and `table` templates only; `hook`, `skills` and `tracker` still return
    a not-yet-available error.
  - `check(dir)` (`detached-cli plugin check [dir]`): strictly validates `plugin.toml` (unknown keys,
    `detached` version, `id`, paths and `{plugin_dir}` targets, pinned `uvx`/`npx`, 36-char tool-name
    cap) and `skills/<name>/SKILL.md` front matter when present; prints every problem with its key and
    exits 1 on any.
  - `test_plugin(dir, opts, cancel)` (`detached-cli plugin test [dir] [--env K=V] [--call <tool> '<json>'] [--hook <event>]`):
    runs the `[mcp]` server in a cleaned `DETACHED_*`-free env with secret defaults and `--env`
    overrides, validates `initialize` and `tools/list` (or one `tools/call`), prints latency and
    redacted stderr (`--hook` is not implemented yet and still returns a not-yet-available error).
- `list(state, ws)` — global installs plus the workspace's (including in-memory `dev` links), with
  `State` (`Off`, `On`, `Consent`, `Broken`), `shadowed`, `dev`, and saved `settings`;
  `active(state, ws, id)` — the unshadowed install of an id.
- `install(state, from, scope)` copies a folder in the off state; `add_dev(state, from, scope)`
  links a local folder in memory only (not copied, never persisted, active without consent prompts);
  `dev_dirs` / `reload_dev` watch and reload dev plugins and restart running MCP servers; `update`
  replaces the copy of the same id and keeps its entry; `set_on`, `set_setting`, `accept` (the
  listed hash), `remove` (unlinks dev plugins without deleting disk files; deletes copies for
  installs).
- `setting_env(state, scope, manifest)` — `PLUGIN_OPT_<UPPER_KEY>` pairs for a plugin's declared settings.
- `provider(state, ws)` — the worktree provider; `Plugin::provider()` / `Provider::load(state)`
  record and reload the one a session used.
- `spec`, `with_spec`, `execute(…, confirmed, cancel)`, `execute_hook(…, stdin, timeout, cancel)` —
  resolve and spawn a `Cmd` after the consent check; `run(spec, cancel)` collects output;
  `rows`/`rows_for` parse a tab's source; `resolve_context` reads git branch/head for global
  actions; `parse_notice` reads optional `{"notice": …}` JSON from stdout; `log_hook_run`,
  `append_log`, `read_log` write/read the ring log.

## Flow
1. A global install lives in `config/plugins/<id>`, a workspace one in
   `data/workspaces/<ws>/plugins/<id>`; a workspace install shadows the global one of its id.
   On/accepted-hash state is the `plugins` block of `settings.json`.
2. A `[[tabs]]` entry has `id`, `title`, and exactly one of `source` or `tui` (argv). A source
   prints a JSON array of objects shown through `columns` (`[key, label]`), with optional
   `detail` (markdown field), `url` (row URL field) and `poll_secs` (`>= 10`); a TUI runs on a PTY
   and has none of those fields. Either may have an `icon` of `TAB_ICONS`.
3. `[[schedules]]` entries have `id`, `every_secs` (`>= 60`) and `run` (argv), counted as commands
   for hash consent and validation.
4. `[[tabs.actions]]` has `id`, `title`, `run` and optional `confirm`. The selected row fills
   `{key}` in arguments and the confirmation; a missing or non-scalar value refuses the command.
5. `with_spec` rereads the manifest, refuses an install that is off or whose files differ from the
   accepted hash, and resolves argv[0]; `execute` also refuses when the confirmed program or args
   changed since the user confirmed.
6. Worktrees (`git::worktree::select_recipe`): the repo's own accepted recipe wins; otherwise the
   first provider by id in the workspace, then among global ones. The session records its
   `Provider` for retries and removal.
7. `[worktree]` has `install` and `teardown` argv, optional `base`, `copies` (ignored files to
   copy) and `removes` (text shown at cleanup). With `profile`, install's stdout must be a JSON
   object of strings, saved as encrypted checkout overrides for that profile.
8. `themes` are paths in the folder; enabled global installs add them to Appearance.
9. `skills/<name>/SKILL.md` (with sibling files) contributes `Source::Plugin` skills and
   `playbooks/<name>.md` contributes `<plugin-id>:<name>` mission playbooks once the plugin is
   enabled and consented ([decision](../../../decisions/2026-12-17-plugin-skills.md)).
10. `[[settings]]` values persist in the plugin's `settings` map inside the `plugins` block of
    `settings.json` and reach every command and server of that plugin as `PLUGIN_OPT_<UPPER_KEY>`.

## Gotchas
- Consent covers the copied files only; programs found on PATH can change on their own.
- A plugin with no commands, `skills/` or `playbooks/` (themes only) is `On` without consent.
- A program is a bare name resolved on PATH's absolute entries, or a file inside the plugin folder;
  never a placeholder. Commands get the login environment with every `DETACHED_*` removed.
- A substituted value at the start of an argument may not look like an option unless a literal
  `--` came earlier.
- Source output and the copied folder are capped at 8 MB.
- A provider that is off or needs review stops the operation with its name. A failed provider
  teardown keeps the checkout, even with force.
- Ids are `a-z`, `0-9`, `-`, at most 40; the folder must be named by the id.
- `{plugin_dir}` expands in all plugin command args without letting row or context values inject
  it.
- `[mcp] run` expands `{plugin_dir}` in args, may name `{binary}` when `[mcp.binary.<target>]` is
  set (downloaded on first use and SHA-256 verified before every spawn), runs with the plugin folder
  as `cwd`, requires pinned versions for `uvx` (`==<version>`) and `npx` (`@<version>`), and
  receives scoped secrets from `plugin:global:<id>` / `plugin:ws:<ws>:<id>` (redacted from its
  stderr log and deleted on remove).

## Tests
- `crates/core/src/plugins.rs`: manifest parsing (including v2 `detail`/`url`/`poll_secs` and
  `[[schedules]]` validation/consent), `parse_notice`, install/update/remove, scopes and shadowing,
  consent (`a_command_runs_only_while_its_files_are_the_accepted_ones`), argv filling, PATH and env.
- `crates/core/src/plugins/git.rs`: `install_from_tag_records_source_and_updates_to_newer_tag_needing_consent`,
  `install_at_sha_branch_and_subdir_and_refuse_missing_ref`,
  `manifest_diff_reports_commands_secrets_hooks_mcp_and_skills`,
  `install_git_enforces_size_cap_and_disables_hooks_and_submodules`.
- `crates/core/src/plugins/catalog.rs`: `catalog_verifies_signature_and_rejects_tampering_and_rollback`,
  `archive_sha256_is_checked_and_install_update_require_consent`.
- `crates/core/src/plugins/log.rs`: `ring_caps_at_256kb_and_keeps_newest_complete_lines`,
  `log_lines_redact_plugin_secrets_per_scope`.
- `crates/core/src/ext_docs.rs`: `standalone_docs_provider_searches_gets_injects_secrets_and_skips_mcp_init`,
  `docs_without_run_shares_mcp_process_and_separate_run_uses_its_own`.
- `crates/core/src/plugins/check.rs`: `scaffold`, `check` (valid and broken manifests, unknown keys,
  paths, skill front matter, pinned `uvx`/`npx`, tool-name cap), and `test_plugin` against `fake_mcp`.
- `crates/app/tests/cli.rs`: `detached-cli plugin new`, `plugin check`, and `plugin test` end-to-end.
- `crates/core/src/sessions/tests.rs`: `mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal`.
- Run: `cargo test -p detached-core plugins` and `cargo test -p detached-app --test all cli::`.
