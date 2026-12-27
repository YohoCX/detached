---
checked: 2026-12-07
covers:
  - crates/core/src/secrets.rs
  - crates/kernel/src/secrets.rs
  - crates/app/src/settings/env.rs
---
# Environment profiles and overrides

## Purpose
The env store: named profiles of variables for defined processes and `detached-cli env run`,
with repository- and checkout-scoped override layers. Names live in the `envProfiles` settings
block; values are encrypted (ChaCha20-Poly1305) in `data/secrets`.

## Public API
- `profiles(state)`, `values(state, profile)`, `save(state, profile, vars)`, `remove(state,
  profile)` — the global profiles; `save` replaces the whole profile.
- `overrides(state, checkout)` — `[repository, checkout]` layers' variable names by profile.
- `save_override(state, checkout, scope, profile, vars)` — replaces one layer; no vars removes it.
- `values_for(state, profile, checkout)` — global, then repository, then checkout values merged.
- In `save` and `save_override` an empty value keeps the stored one (an error when there is none).
- Kernel: `EnvEdit` and `overrides_in(cx, scope, checkout)` run on the serving host.

## Flow
1. Settings › Environments edits the global profile or the selected repository or checkout layer
   on the selected machine through `EnvEdit`; it shows names only and takes values in masked fields.
2. A defined process with a `profile` (`processes::start_run`) and an allowed terminal
   (`detached-cli env run`, asked once per tab, using the tab's starting checkout) get
   `values_for`.
3. A plugin worktree provider with `profile` writes a checkout layer from its install's JSON
   stdout; removing a managed worktree clears its checkout layers (`clear_worktree`).
4. The key normally lives in the credential store (`env-store-key`). A Linux host started with
   `--host-service` keeps it in `data/env-store.key` instead: copied from the keyring on first
   read of an existing store, created on first save of a new one. Any launch on that data
   directory uses the file once it exists.

## Gotchas
- The repository layer is keyed by the canonical git common directory, so it follows linked
  worktrees; the checkout layer by the canonical checkout path.
- A profile exists if any layer has it: `values_for` errors only when none does. Global values
  are filtered to the names in settings.
- Profile names are letters, digits, `.`, `_`, `-`; variable names are shell identifiers; values
  may not contain NUL.
- Errors never carry keyring or decrypted text: a locked credential store asks to unlock it; a
  wrong key or corrupt file says the key does not open it.
- `env-store.key` must be a private 32-byte regular file. A lost key cannot be replaced over an
  existing store. Forge tokens stay in the credential store.

## Tests
- `crates/core/src/secrets.rs`: `values_stay_out_of_settings_and_the_file_and_an_empty_one_keeps_the_old`,
  `repository_and_checkout_overrides_merge_in_order`, `without_its_key_the_store_says_so`,
  `an_invalid_store_does_not_disclose_its_plaintext`, and on Linux
  `the_host_env_key_survives_restart_without_the_keyring`,
  `a_host_can_save_a_new_profile_without_a_keyring_but_cannot_replace_a_lost_key`.
- Kernel: `env_edits_and_override_reads_resolve_on_the_host` (`crates/kernel/src/secrets.rs`).
- UI: `an_environment_is_made_for_all_or_for_one_repository` (`crates/app/tests/person/settings.rs`); provider overrides
  in `mission_assembly_uses_the_approved_provider_and_keeps_it_for_removal` (`crates/core/src/sessions/tests.rs`).
- Run: `cargo test -p detached-core secrets`.
