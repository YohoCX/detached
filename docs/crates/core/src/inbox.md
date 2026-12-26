---
checked: 2026-12-25
covers:
  - crates/core/src/inbox.rs
---
# core::inbox

## Purpose
Persists `kernel::inbox`'s state in `messages.json` in the host's data directory.

## Public API
- `Saved`: `inboxes` by conversation id, `groups`, `wake` ids, pending worker `dispatches`, and the
  `watches` (`Watched`) that have not said their word.
- `Message`: id, sender, text, reply id, `read`, `read_bytes` (delivered bytes) and `report`.
- `Store::open(core)`, `load()` (missing file is empty) and `save(&saved)` (atomic replace).

## Flow
1. The kernel loads once at startup; one writer task saves each change, then publishes it.
2. On load, a pending dispatch becomes an "interrupted" report to its conductor, and a wake
   conversation with an unread report is woken.

## Gotchas
- After a failed load the kernel refuses every write, so a bad file is never overwritten.
- Paths with a symlink anywhere along them are rejected.

## Tests
`crates/core/src/inbox.rs`: a store round trip and messages saved before `read_bytes`.
Run `cargo test -p detached-core inbox::`.
