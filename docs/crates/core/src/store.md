---
checked: 2026-12-07
covers:
  - crates/core/src/store.rs
---
# core::store

## Purpose
Where Detached keeps its files: the config, data and cache folders (`Tiers`), and a repo's agent
store of skills, Council roles and modes, playbooks, profiles, worktree recipes and process
definitions in three scopes, with Share / Make local moves and per-item acceptance. Why:
docs/decisions/2026-11-12-storage-scopes.md and 2026-11-12-write-git-dir-store.md. Callers: the
app's `main`, `detached-cli`, `core::skills`, `core::processes`, `core::playbooks`, `core::secrets`,
`core::watch`, `kernel::sharing` (see [kernel::sharing](../../kernel/src/sharing.md)).

## Public API
- `Tiers { config, data, cache }`, `Tiers::detect()`: the folders from `DETACHED_CONFIG_DIR`,
  `DETACHED_DATA_DIR`, `DETACHED_CACHE_DIR`, else the OS's.
- `Kind`: the seven kinds, `ALL`, `dir()` (folder name), `title()` (the Sharing page's).
- `Scope`: `Local` (`<git common dir>/detached/local/`), `Shared` (`<repo>/.detached/`), `Personal`
  (the config dir, roles and modes only).
- `Files` / `Links`: an item's files and links by relative path; an empty path is a one-file item.
- `Item { kind, name, scope, path, hash, trusted, overridden }`.
- `RepoStore::open(state, repo)`: the canonical repo, its local and shared roots.
- `defaults` / `set_default`: a kind's scope for new items, in `<local>/sharing.json`.
- `path`, `item`, `list(state, kind)`: every item of a kind, scopes in order, later same names
  `overridden`.
- `load(state, kind, name, builtin)`: the files of the item that wins, if accepted.
- `accept`, `write`, `move_item`: accept an item's current hash, create an item, Share or Make local.
- `accepted_items(settings)`, `revoke(state, path)`: the `storeTrust` block of settings, by path.

## Flow
1. `open` (`store.rs:161`) asks git for the common dir, so linked worktrees share the local store
   and defaults; each checkout has its own shared folder.
2. `path` takes a single file name other than `.detached-trash`, and refuses a symlink anywhere
   along the result.
3. `item` reads the item (`read`), hashes it, and is trusted when `Personal` or when `storeTrust`
   holds this path with this hash.
4. `load` (`store.rs:263`) picks the first item of the name: accepted, it re-reads and re-hashes;
   not accepted, `None`; no item, `builtin`.
5. `write` (`store.rs:299`) locks the local root, uses the kind's default scope (`Local` when
   unset), creates without overwriting and, in `Local`, remembers the new hash as accepted.
6. `move_item` (`store.rs:312`) needs an accepted, unchanged item; it remembers the hash at the
   destination, stages a copy with modes and links, publishes it, renames the source into
   `<local>/trash/` (pruned after 7 days) and forgets its hash. A refused move forgets the one at the destination.
7. `hash` (`store.rs:524`) covers length-prefixed `/`-joined paths and bytes, then links after a
   marker no path length can take.

## Gotchas
- A name present but not accepted hides the built-in: `load` returns `None`, not `builtin`.
- Acceptance is per absolute path and hash: any edit, to a file or a link, asks again; a move
  carries it to the new path.
- `remember` leaves an unreadable `storeTrust` block alone instead of overwriting it.
- A link must be relative, stay inside the item and point at something the item holds; Windows
  refuses to copy one.
- A publish never replaces an existing destination; a failed rename after the copy keeps the
  original and says where both are.
- With `DETACHED_CONFIG_DIR` set, data and cache default to its `data/` and `cache/`; an empty
  override is an error.
- `Personal` is read only here: new items go to `Local` or `Shared`.

## Tests
- `crates/core/src/store.rs`: `overrides_keep_config_itself_and_split_the_sandbox_tiers`,
  `config_override_is_the_folder_itself`, `empty_overrides_are_errors`,
  `os_tiers_use_the_existing_identifier`,
  `precedence_blocks_an_unaccepted_override_instead_of_falling_back`,
  `share_and_make_local_round_trip_a_skill_and_show_in_git_status`,
  `failed_trust_save_leaves_a_move_retryable`, `moves_prune_only_trash_older_than_seven_days`,
  `shared_changes_and_foreign_local_items_need_the_exact_hash_once`,
  `defaults_and_local_items_are_shared_by_linked_worktrees_for_every_kind`,
  `moves_refuse_collisions_and_paths_cannot_escape_the_store`,
  `symlinked_roots_and_skill_attachments_are_refused`,
  `editing_a_skill_attachment_invalidates_its_acceptance`, and more on publish and trash.
- `crates/app/tests/person/trees.rs` through the Sharing page.
- Run: `cargo test -p detached-core store::`.
