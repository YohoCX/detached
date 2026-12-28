---
checked: 2026-12-28
covers:
  - crates/core/src/logger.rs
  - crates/core/src/app_log.rs
---
# core::logger

## Purpose

Writes what the app did to `<data>/logs/detached.log`. What may stand there and what never:
docs/decisions/2026-12-28-a-log-file.md.

## Public API

- `start(data_dir, kind)`: from here on the process writes; before it every line is dropped.
- `info`, `warn`, `write(level, part, text)`; `again(part, text)` is a failure that may repeat: the same words are
  written once in ten minutes.
- `flush()` waits a second at most; `end(text)` writes the last words and flushes.
- `path(data_dir)`; `took(duration)` in words.
- `app_log::{keep, clear, load}`: the lines of part `notice`, which Settings shows. `kernel::activity` keeps them.

## Flow

1. A caller puts a line into a queue. The thread `log` takes all that waits, redacts it and appends it in one write.
2. It holds the lock of `detached.lock` meanwhile. At 5 MB the file becomes `detached.1.log`, and so on up to 5.
3. `start` is also the logger of the crate `log`: warnings and errors of libraries, and `info` of our own crates that do
   not know core (`crates/remote`).
4. The panic hook writes the panic and flushes.

## Gotchas

- Never hand over the words of a chat, a mission's name, a question or arguments with a message: `redact` knows secrets
  only.
- `again` knows a repeat by its words: leave times and counts out of them.
- iroh speaks through `tracing`, which is not caught; `crates/remote/src/link.rs` tells why a line ended.
- Mirrors of another machine's sessions are not told here: that machine tells them.

## Tests

`crates/core/src/logger.rs`, `app_log.rs`, `git/story.rs`, `proc/story.rs`; `crates/app/tests/session_cli.rs` reads the
file of a real run. In a test, `testutil::logged()` starts the log of the test process and reads it.
