---
covers:
  - crates/core/src/crash.rs
  - crates/core/src/crash
  - crates/kernel/src/crash.rs
---
# core::crash

## Purpose

Records Rust panics and native crashes so the kernel can show a notice on the next start.

## Public API

- `save(config_dir, info)` writes a Rust panic report with a backtrace.
- `newest(config_dir)` returns the newest report in `crashes/` by filename.
- `install(config_dir)` recovers any native marker and installs fatal signal handlers on Linux
  and macOS. It returns an I/O error if setup or recovery fails.

## Flow

1. The primary process claims ownership before opening the marker file and installing the
   handlers (`crates/app/src/main.rs:69`).
2. A fatal signal writes the PID and signal number to the open marker file. The handler restores
   the default action and raises the signal again (`crates/core/src/crash/native.rs:38`).
3. The next primary process converts the marker into a report and clears the marker. The report
   uses the PID to identify the systemd coredump on Linux or the system crash report in macOS
   Console.
4. The kernel offers to open the newest report and remembers the filename it showed
   (`crates/kernel/src/crash.rs:13`).

## Gotchas

- Detached keeps the newest 20 reports. The OS controls whether it saves a native dump.
- Smoke and debug session launches skip native marker installation. Windows uses the Rust panic
  hook.

## Tests

- `crates/core/src/crash.rs` checks panic report contents and retention.
- `crates/core/src/crash/native.rs` checks recovery from the recorded bytes on Linux and macOS.
- Run with `cargo test -p detached-core crash::`.
