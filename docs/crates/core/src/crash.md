---
checked: 2026-12-07
covers:
  - crates/core/src/crash.rs
  - crates/core/src/crash
  - crates/kernel/src/crash.rs
---
# core::crash

## Purpose

Records Rust panics and native crashes in `<config>/crashes/` so the next start offers a notice.

## Public API

- `save(config_dir, info)` writes a panic report with a backtrace, and a line to the log file; it never panics.
- `newest(config_dir)` returns the newest report (names are UTC times).
- `install(config_dir)`, Linux and macOS: recovers a native marker, installs fatal signal handlers.
- `kernel::crash::check(cx)` notifies once per new report.

## Flow

1. Every process sets the panic hook; only the one that claimed ownership calls `install`.
2. A fatal signal writes the PID and signal to `crashes/native-pending`, restores the default
   action and raises the signal again.
3. The next owner turns the marker into a report naming `coredumpctl info <pid>` (Linux) or
   Console's crash reports (macOS), then empties it.
4. `check` remembers the shown report in `ui.json` (`crash.seen`) and offers to open it.

## Gotchas

- Only the newest 20 reports are kept; whether a native dump exists is up to the OS.
- `--smoke` and `--session` launches record no native crashes; an `install` error is ignored.

## Tests

`crates/core/src/crash.rs` (report contents, retention) and `crates/core/src/crash/native.rs`
(marker recovery). Run `cargo test -p detached-core crash::`.
