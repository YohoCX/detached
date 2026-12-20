# Second read of shellio: settled reliability and terminal improvements

2026-12-20, settling the second read of shellio at `c8100168`, after
[the first read](2026-12-01-from-shellio.md).

- **Hosted terminals and VT backend:** host emulator snapshot restore on journal rollover and
  evicted viewers, bounded PTY input (256 KiB) and reply (64 KiB) queues with separate resize
  delivery, single-leader control with explicit take-over (`crates/kernel/src/pty.rs`), Linux
  durable `--pty-broker` surviving owner crashes (`crates/kernel/src/pty/broker.rs`), host theme
  palette and focus reports 1004 (`crates/app/src/terminal/ghostty.rs`, `crates/app/src/terminal/mod.rs`),
  next-frame redraw coalescing, IME preedit/commit (`crates/app/src/terminal/ime.rs`), AccessKit
  terminal text (`crates/app/src/terminal/view.rs`), and `libghostty-vt` 1.0.2 verified against
  signed checksums with an exact Zig 0.17.1 check (`crates/app/build.rs`).
- **Process, instance and update safety:** terminal shutdown by PID and start time with
  `SIGHUP`+`SIGCONT` before `SIGKILL` (`crates/core/src/os/terminal_session.rs`), session and group
  process accounting with a `partial` flag (`crates/core/src/os/process.rs`), macOS atomic
  `RENAME_SWAP` bundle swap with fsynced journal, `--smoke` check, rollback and `codesign -R`
  (`crates/core/src/update/mac.rs`), Unix single-instance file lock with socket handoff
  (`crates/core/src/owner/unix.rs`), and combined Keychain lookup fallback
  (`crates/core/src/accounts/store.rs`).
- **Control CLI and shell-to-agent mail:** `detached-cli events --follow [--after <epoch:seq>]`
  with snapshot reset, stable exit codes (69, 74, 75) and non-retried mutations, plus
  `detached-cli msg` with runtime `Generation` preconditions (`crates/cli/src/main.rs`,
  `crates/kernel/src/inbox.rs`).
- **Forge, history, keymap and checks:** GitLab diff-position SHA pinning, approve with SHA,
  `mergeRequestRequestChanges` and GitHub batched reviews (`crates/core/src/forge/gitlab.rs`,
  `crates/core/src/forge/github.rs`); editor line history and two-revision compare
  (`crates/app/src/history/log.rs`); in-app shortcut recording, conflict checks, live reload and
  formatting-preserving `keymap.json` edits (`crates/app/src/keymap.rs`,
  `crates/app/src/keymap/page.rs`); workspace dependency layer test
  (`crates/core/tests/workspace_layers.rs`); `make check-linux-docker` (`scripts/check-linux-docker.sh`)
  and `make linux-stand` (`scripts/linux-stand.sh`).

Why: shellio's backend and platform probes exposed concrete bugs and reliability gaps in terminal
reattach, process cleanup, forge reviews and macOS updates.

Rejected: prototype conformance through passports, autonomous execution with ralphex, a CLI for
every action, shellio's agent messaging (Detached's inbox already does more), and the GTK/DMA-BUF
build. Remaining platform checks and macOS PTY broker work continue in `0.10.0`.
