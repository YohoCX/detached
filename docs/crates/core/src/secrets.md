---
covers:
  - crates/core/src/secrets.rs
  - crates/kernel/src/secrets.rs
  - crates/app/src/settings/env.rs
---
# Environment profiles and overrides

## Purpose

The env store supplies named profiles for defined processes and `detached-cli env run`.
A session provider can populate a checkout's override as part of worktree setup.

## Public API

- `profiles(state)`, `values(state, profile)`, `save(state, profile, vars)` and
  `remove(state, profile)` manage the global profile.
- `overrides(state, checkout)` returns variable names for the repository and checkout.
- `save_override(state, checkout, scope, profile, vars)` replaces one scoped layer.
  Omitted names are removed. An empty value keeps a previously stored value.
- `values_for(state, profile, checkout)` returns merged values for a checkout.

## Flow

1. Settings › Env profiles edits the global profile or the selected repository or checkout
   layer on the selected machine. Global names come from that machine's settings snapshot.
   Named calls save and remove profiles and read and write checkout layers on the serving kernel.
   The editor shows names and takes new values through masked fields.
2. In a defined process or an authorized terminal, the store applies global values, values
   shared by the repository's checkouts, and then values for the checkout
   (`crates/core/src/secrets.rs:171`). Terminal requests use the tab's starting checkout.
3. Plugin provider setup can write a checkout layer from JSON stdout. The process picker
   includes profiles present only in the active checkout. Successful managed worktree
   removal clears its checkout layer.

## Gotchas

- The repository scope is keyed by the canonical Git common directory. The checkout scope
  is keyed by its canonical path. Repository values therefore follow linked worktrees.
- Values and scoped profile metadata live in the encrypted store. Global variable names
  stay in the settings block. Provider JSON stdout stays out of session progress and logs.
- A credential store access failure asks the user to check that the store is running and
  unlocked. Refusals omit raw keyring and decrypted JSON errors.

## Tests

Core tests in `crates/core/src/secrets.rs` check encryption, the key-missing error, and
scope precedence. They also cover refusal of malformed encrypted data without disclosing it.
`crates/kernel/src/secrets.rs` covers host routing, linked worktree layers, and locked credentials
with a fake store. `crates/app/tests/settings.rs` exercises the Env page across a machine switch.
Session tests cover provider-created overrides and their removal.
