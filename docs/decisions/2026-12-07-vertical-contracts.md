# Parallel verticals and their contracts

2026-11-04, the owner, for the native port. Recorded 2026-12-07; still the rule for parallel work.

- Work runs as verticals, one worktree and branch each, each owning its directory under
  `crates/app/src` and its test file. The port's were F (foundation) and V1 repos, V2 files,
  V3 search, V4 history, V5 forge, V6 ship, V7 terminal, the names docs/KEYMAP.md's Owner column
  uses beside later plan steps.
- Cross-vertical calls go through the provider's `api.rs`, and shared state through the kernel.
  The provider fills in the bodies without changing signatures; callers build against them.
- Changing an existing signature or meaning takes the owner's agreement.
- Adding a missing piece (a field, a variant, a function) is lighter: a stub in the provider's
  `api.rs` or the kernel, in its own small commit on main, without changing what is there.
- Registration points (`actions.rs`, `keymap.rs`, each feature's `register(cx)`, `ui/`) are
  append-only; a feature registers its own apps, document kinds, shell slots and Settings pages.

Rejected: a vertical changing another's signatures or reaching into its internals from its own
branch.
