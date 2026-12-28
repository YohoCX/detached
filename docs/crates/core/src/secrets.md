---
checked: 2026-12-28
covers:
  - crates/core/src/secrets.rs
  - crates/core/src/secrets
  - crates/kernel/src/secrets.rs
  - crates/app/src/settings/env.rs
---
# Environments

## Purpose
The env store: named environments of variables for defined processes, request files and
`detached-cli env run`, set at three levels. Settings keep the names, `data/secrets` the values,
encrypted (ChaCha20-Poly1305).

## Public API
- `Place` — where one is set: `Everywhere`, `Workspace(id)`, `Repository(workspace, repo)`;
  `names(settings)` are those set there. `places(settings, workspace, repo)` lists the places a
  repository gets them from, the nearest last.
- `save_in(state, place, profile, vars, new)` — sets a whole environment; an empty value keeps the
  stored one, a `new` one replaces none. `change` sets and takes out single variables. `remove`.
- `environments(settings, workspace, repo)` — each variable's nearest `Level`, from Settings alone;
  `listed(state, at)` adds what a plugin gave the checkout.
- `values_for(state, profile, at)` — the values of all levels, the nearest wins.
- `At` (`settings::repo_defaults`) — a path seen from a workspace; without one, from the first that
  has it.
- Kernel: `EnvEdit` and `overrides_in(cx, scope, checkout)` run on the serving host.

## Flow
1. Settings › Environments and the Repositories page edit a level on the selected machine through
   `EnvEdit`; they show names only and take values in masked fields.
2. A defined process with a `profile` (`processes::start_run`) and an allowed terminal
   (`detached-cli env run`, asked once per tab, using the tab's starting checkout) get
   `values_for`.
3. A plugin worktree provider with `profile` writes a layer of the checkout alone from its
   install's JSON stdout (`save_checkout`); nothing else can. Removing a managed worktree clears it
   (`clear_worktree`).
4. The key normally lives in the credential store (`env-store-key`). A Linux host started with
   `--host-service` keeps it in `data/env-store.key` instead: copied from the keyring on first
   read of an existing store, created on first save of a new one. Any launch on that data
   directory uses the file once it exists.

## Gotchas
- One change holds the settings' lock and the store's: new values are written before the names, what
  goes only after them, and a failed save of the names puts the old values back.
- A value whose name Settings do not have is never read. `prune` drops those of a workspace after
  an exception or the workspace went.
- `RepoException.alone` (an empty `environments` in 0.11.3) keeps out what the workspace shares.
- Up to 0.11.3 one repository's values had one key for all workspaces; `adopt` moves them at start.
  What was set for a repository in all workspaces or for one checkout is not read.
- Profile names are letters, digits, `.`, `_`, `-`; variable names are shell identifiers; values
  may not contain NUL.
- Errors never carry keyring or decrypted text: a locked credential store asks to unlock it; a
  wrong key or corrupt file says the key does not open it.
- `env-store.key` must be a private 32-byte regular file. A lost key cannot be replaced over an
  existing store. Forge tokens stay in the credential store.

## Tests
- `crates/core/src/secrets.rs`: `values_stay_out_of_settings_and_the_file_and_an_empty_one_keeps_the_old`,
  `the_nearest_of_the_levels_wins_and_each_variable_says_its_own`,
  `a_repository_of_two_workspaces_has_values_of_its_own_in_each`,
  `a_new_environment_replaces_none_and_an_unclear_one_is_refused`,
  `a_value_is_not_changed_when_its_name_cannot_be_saved`, `variables_set_at_once_are_all_kept`,
  `what_one_repository_had_in_0_11_3_is_still_its_own`, `without_its_key_the_store_says_so`,
  `an_invalid_store_does_not_disclose_its_plaintext`, and on Linux
  `the_host_env_key_survives_restart_without_the_keyring`,
  `a_host_can_save_a_new_profile_without_a_keyring_but_cannot_replace_a_lost_key`.
- Kernel: `env_edits_and_override_reads_resolve_on_the_host` (`crates/kernel/src/secrets.rs`).
- UI: `an_environment_is_made_for_all_or_for_one_repository`,
  `an_environment_says_where_its_variables_come_from` (`crates/app/tests/person/settings.rs`); provider overrides
  in `mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal` (`crates/core/src/sessions/tests.rs`).
- Run: `cargo test -p detached-core secrets`.
