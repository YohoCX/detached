---
checked: 2026-12-28
covers:
  - crates/core/src/secrets.rs
  - crates/core/src/secrets
  - crates/kernel/src/secrets.rs
  - crates/kernel/src/proc/environment.rs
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
- An agent's `env` (`EnvAct`) goes through `proc/environment.rs` to `change` or `remove`, at the level of a
  workspace or a repository; `processes::Given::is_old` tells which runs still have the old values.
- Kernel: `EnvEdit` and `overrides_in(cx, scope, checkout)` run on the serving host.

## Flow
1. Settings › Environments and the Repositories page edit a level on the selected machine through
   `EnvEdit`; they show names only and take values in masked fields.
2. A defined process with a `profile` (`processes::start_run`) and a terminal
   (`detached-cli env run`, asked once per tab while a window is open, or allowed in a user's
   shell when no window is open, using the tab's workspace and live folder) get `values_for`.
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
- A computer on 0.11.3 still sends `SaveOverride`: a repository's goes to its workspace's level, a
  checkout's is refused in words.
- Up to 0.11.3 one repository's values had one key for all workspaces; `adopt` moves them at start.
  What was set for a repository in all workspaces or for one checkout is not read.
- Profile names are letters, digits, `.`, `_`, `-`; variable names are shell identifiers; values
  may not contain NUL.
- An agent's value is a `Hidden`: it is read from the call and prints and serializes as `[redacted]`.
  `Tool::hidden` blanks it in the provider's own record of the call before the chat keeps it. The provider's
  transcript on disk still has it.
- `envClosed` in Settings refuses an agent's `env`; reading the names stays.
- Errors never carry keyring or decrypted text: a locked credential store asks to unlock it; a
  wrong key or corrupt file says the key does not open it.
- `env-store.key` must be a private 32-byte regular file. Forge tokens stay in the credential store.
- Once the key is gone for good (`TokenStore::is_gone`), the next change moves the store to
  `data/secrets.bad[.N]`, begins an empty one and tells of it (`AppState::set_aside`). Reads alone move
  nothing, and a store that is locked, refuses or has another key leaves the file where it is.
- The names stay in Settings then; `values_for` fails for an environment whose variable has no value.

## Tests
- `crates/core/src/secrets.rs`: `values_stay_out_of_settings_and_the_file_and_an_empty_one_keeps_the_old`,
  `the_nearest_of_the_levels_wins_and_each_variable_says_its_own`,
  `a_repository_of_two_workspaces_has_values_of_its_own_in_each`,
  `a_new_environment_replaces_none_and_an_unclear_one_is_refused`,
  `a_value_is_not_changed_when_its_name_cannot_be_saved`, `variables_set_at_once_are_all_kept`,
  `what_one_repository_had_in_0_11_3_is_still_its_own`, `without_its_key_the_store_says_so`,
  `a_store_whose_key_is_gone_is_put_aside_at_the_next_change`, `a_store_stays_while_its_key_may_come_back`,
  `an_invalid_store_does_not_disclose_its_plaintext`, and on Linux
  `the_host_env_key_survives_restart_without_the_keyring`,
  `a_host_can_save_a_new_profile_without_a_keyring_but_cannot_replace_a_lost_key`.
- `crates/core/src/backend/tool/own.rs`: `a_value_an_agent_sets_is_nowhere_in_its_call`.
- Kernel: `env_edits_and_override_reads_resolve_on_the_host` (`crates/kernel/src/secrets.rs`).
- Agents: `an_agent_sets_a_value_and_restarts_what_uses_it` (`crates/app/tests/person/processes.rs`).
- UI: `an_environment_is_made_for_all_or_for_one_repository`,
  `an_environment_says_where_its_variables_come_from`, `environments_begin_anew_when_their_key_is_gone`
  (`crates/app/tests/person/settings.rs`); provider overrides
  in `mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal` (`crates/core/src/sessions/tests.rs`).
- Run: `cargo test -p detached-core secrets`.
