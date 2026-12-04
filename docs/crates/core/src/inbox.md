---
checked: 2026-12-02
covers:
  - crates/core/src/inbox.rs
---
# core::inbox

## Purpose
Persists cross-repository conversation groups and inboxes for `kernel::inbox` in the host's data directory.

## Public API
- `Saved` holds groups, inboxes conversation IDs with wake enabled, and pending worker dispatches keyed by worker ID.
- `Inbox` holds messages in delivery order. `Group` holds its name and member conversation IDs.
- `Message` holds the sender, text, ID, optional reply ID, read status, delivered byte count and report flag. Older messages default to zero delivered bytes.
- `Store::open(core)` resolves `messages.json` in the data directory.
- `Store::load()` reads the snapshot. A missing file returns an empty snapshot.
- `Store::save(&saved)` atomically replaces the snapshot.

## Flow
1. The kernel loads on startup and serializes changes through one writer.
2. `Store::save` creates the data directory as needed and atomically replaces `messages.json`.
   The kernel publishes the updated state after the write succeeds.

## Gotchas
- A failed load prevents the kernel from replacing the file. Read and write operations reject symlinked storage files.

## Tests
- `crates/core/src/inbox.rs` round-trips groups, wake preferences and a read report through the store and loads messages saved before byte cursors.
- Run `cargo test -p detached-core inbox::`.
