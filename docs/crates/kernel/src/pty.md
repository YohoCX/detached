---
checked: 2026-12-07
covers:
  - crates/kernel/src/pty.rs
  - crates/core/src/os.rs
  - crates/app/src/terminal
---
# kernel::pty

## Purpose
The kernel owns live shell and plugin PTYs. A hosted PTY keeps a journal and a host emulator that
answers VT queries with no client attached; every viewer rebuilds its screen from the same ordered stream.

## Public API
- `Ptys::local_shell` / `local_plugin` start a local PTY and return a `Local` lease; dropping it
  (closing the tab) stops the PTY.
- `Scope::open_pty(cx, cwd)` starts a shell on the host and returns its `HostedPty` (in `calls.rs`).
- `Scope::open_plugin_tui(cx, tab)` (`plugins.rs`) and `Scope::open_agent_terminal(cx, cwd, id, install)`
  (`agents.rs`, types the provider's login or installer once) also return a `HostedPty`.
- `Scope::attach_pty(cx, pty, offset)` opens a `PtyLink`: offset 0 with a fresh emulator, or the
  next offset of an existing one. `Scope::close_pty(cx, pty)` stops it.
- `PtyLink::recv` yields `Event::Changed` (output or resize), `Ready { next }` and `Exited`;
  `send` and `input` work only after `Ready`.
- `Ptys::set_emulator(factory)` installs the app's emulator; hosted PTYs refuse to start without one.

## Flow
1. The host checks the workspace and spawns in a directory on its own filesystem with
   `core::proc::pty::spawn`. Shells get `TERM`, `COLORTERM`, the owner socket (`DETACHED_SOCKET`) and
   on Linux the display env; plugin TUIs get only their approved env.
2. On Unix a shell starts in login mode with `os::login_shell`: the account's shell, then `$SHELL`,
   then `/bin/sh`; the child sees it in `SHELL`.
3. Three threads per PTY: wait, read, write. Input and resize share one ordered queue; a resize is
   journaled under the journal lock so SIGWINCH output follows it.
4. The journal feeds the host emulator before publishing each change to subscribers.
5. `serve` replays from the requested offset to the journal end at attach time, sends `Ready`,
   then streams live and applies controls. A dropped link leaves the process running.
6. Child exit, `close`, a lease drop or app quit removes the run. Disabling, removing or replacing
   a plugin closes its superseded hosted TUIs.

## Gotchas
- IDs belong to the host boot and workspace; keep a `HostedPty` with its scope. A close or attach
  from another workspace fails as "ended".
- The journal keeps up to 8 MiB or 8,192 changes per PTY; an older offset is refused while the PTY
  and caught-up viewers keep running. A zero-size or invalid resize is refused.
- A local view's document ID is independent of the PTY ID the owner socket uses.
- Under `cfg(test)` or core's `e2e` feature an executable `$SHELL` wins, so tests skip the owner's rc files.

## Tests
- `crates/kernel/src/pty.rs`: `the_pty_starts_the_selected_shell_in_login_mode`,
  `history_keeps_only_offsets_inside_both_retention_limits`, `a_hosted_plugin_uses_its_spec_and_releases_its_id_on_exit`.
- `crates/kernel/src/calls.rs`: `a_host_pty_keeps_its_shell_and_size_when_the_client_leaves` (two
  headless kernels: output, input bursts, resize, replay, offset refusal, close).
- `crates/core/src/os.rs`: `login_shell_prefers_the_account_then_the_environment`.
- `crates/app/tests/terminal.rs` (local terminal tabs) and `crates/kernel/src/plugins.rs`
  (`a_hosted_action_rechecks_argv_and_disabling_stops_the_host_pty`).
- Run: `cargo test -p detached-kernel pty` and `make ui-test t=terminal`.
