---
checked: 2026-12-07
covers:
  - crates/core/src/settings.rs
---
# core::settings

## Purpose
`settings.json` in the config directory: workspaces, per-repo accounts and MR remotes, the git path,
and every module's block under its own top-level key. `AppState::update` is its only
writer; the kernel reads it through a snapshot that reloads when `revision()` moved
(docs/decisions/2026-12-07-kernel.md, [kernel::workspace](../../kernel/src/workspace.md)).
Text size is read here too; see [appearance](../../app/src/appearance.md).

## Public API
- `Settings`: the known fields plus `other`, the blocks and keys this build does not know.
  `Workspace`: `id` (8 chars, made once), `name`, `folders`, `excluded_repos`, `other`.
- `Settings::load(dir)`, `block::<T>(name)` (`None` when absent or not a `T`), `file_problem()`,
  `invalid_blocks()` (known fields and module blocks that did not parse).
- `read_json(file, move_aside)` and `FileProblem`: shared with `keymap.json` and other JSON files.
- `set_aside_broken(core)`: at the start, moves the other files of the app that hold no JSON to `.bad`, so their
  stores begin anew. A file of another shape stays: a newer version may have written it. `accounts.json` stays too:
  Connections tells of it, on another machine as well.
- `AppState::set_aside(file, why)` does it to one file while the app runs; the kernel's next refresh takes it from
  `take_set_aside()` and shows it.
- `AppState::get_settings()`, `revision()` (bumped by each saved change).
- `AppState::set_block(name, value)`, `change_block::<T>(name, edit)`: a module's block.
- Workspaces: `add_folder`, `remove_folder`, `exclude_repo`, `include_repo`, `save_workspace`,
  `remove_workspace`, `assign_ids`, `list_repos(id)`, `all_repos()` (one repo listed once).
- `set_repo_account`, `set_forge_account`, `set_mr_remote`: `None` removes. Each is for all checkouts of a
  repository and takes the place of what one had alone; `kept` finds what is chosen for a checkout.
- `set_git_path(path)`: saves and swaps the live `Env`; returns its `EnvInfo`.
- `keymap_overrides()`, `read_keymap()`: `keymap.json`, read only.

## Flow
1. Boot: `Settings::load` parses the file as a map. Each known field that fails goes to
   `recovery.invalid` as raw JSON; the rest lands in `other` (`settings.rs:165`).
2. A file that is not JSON is hard-linked to `settings.json.bad[.N]` and removed; load returns
   defaults with `file_problem()` set. The kernel shows it once through `Activity::config_problem`.
3. A writer calls `update(f)`, which takes `sessions::lock` (`.sessions.lock` in the config dir).
4. `update_locked` reads the current file under the lock so another process's latest valid
   changes survive. A missing or unreadable file falls back to the in-memory settings.
5. `f` edits the copy; an error leaves file, memory and revision as they were.
6. `save` writes pretty JSON through `store::atomic`, putting `recovery.invalid` values back as
   they were (`settings.rs:228`).
7. Memory takes the copy, `revision` goes up; the kernel's `settings::refresh` reloads its
   snapshot on the next `blocking::run`.

## Gotchas
- A block's key must not be a known field: `set_block("gitPath", …)` fails (`check_block_name`).
- A malformed known field is kept on disk until its own writer runs (`update_field` drops it from
  `recovery.invalid`). A malformed module block stays in `other`; `change_block` replaces it with
  `T::default()` plus the edit.
- `invalid_blocks` lists only the blocks registered in it; a new module block must add a `check!`.
- When the file has a problem with no backup (unreadable, could not move aside), every save fails.
- If the file becomes malformed while the app runs, the next write preserves the broken file
  and applies the edit to the last loaded settings. A failure to back up the file blocks the write.
- `Workspace.active` is still written for older builds; one workspace shows at a time.
- `remove_workspace` keeps the folders on disk. `add_folder(None, …)` makes `Default` when empty.
- `save` is private: a save outside `update` does not compile (the doc test).
- Account saves bump `revision` without touching `settings.json`.

## Tests
- `crates/core/src/settings.rs`: `round_trips`, `text_size_defaults_and_clamps`,
  `adding_to_a_missing_workspace_leaves_settings_alone`,
  `lists_one_workspace_s_repos_or_all_once_and_a_delete_keeps_the_folder`,
  `ids_are_given_once_and_active_and_unknown_fields_are_kept`,
  `invalid_file_is_kept_aside_not_overwritten`, `malformed_blocks_are_reported_and_kept_until_edited`,
  `saving_after_file_corruption_preserves_the_last_loaded_settings`,
  `failed_save_leaves_memory_unchanged`, `the_0_5_0_file_loads_and_saves_unchanged`
  (`crates/core/tests/fixtures/settings-0.5.0.json`),
  `each_writer_changes_only_its_keys_and_keeps_a_block_it_does_not_know`,
  `a_block_is_kept_under_its_name_and_a_known_key_is_not_one`.
- Blocks: `keep_awake_defaults_to_auto_and_round_trips` (`crates/core/src/os/sleep.rs`).
- Run: `cargo test -p detached-core settings::`.
