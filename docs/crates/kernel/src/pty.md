# Host terminals

## Purpose

The kernel owns live shell and plugin PTYs. The host emulator answers VT queries even with no
clients attached. Each viewer reconstructs its screen from the same ordered stream.

## Public API

- `Scope::open_pty(cx, cwd)` starts a shell in a host workspace and returns its `HostedPty`.
- `Scope::open_plugin_tui(cx, tab)` starts the approved plugin command on the host.
- `Scope::open_agent_terminal(cx, cwd, id, install)` starts a host shell and types the
  provider's login or installer command once.
- `Scope::attach_pty(cx, pty, offset)` opens a `PtyLink` on the current subscription. Start at
  zero with a fresh emulator or pass the next offset of an existing emulator.
- `PtyLink::recv` yields ordered output and resize events, the replay boundary and exit.
  `PtyLink::send` and `PtyLink::input` become available at the replay boundary.
- `Ptys::set_emulator(factory)` installs the app's host emulator before hosted PTYs can start.
- `Scope::close_pty(cx, pty)` explicitly stops the process by ID.
- `Ptys::open_plugin(workspace, spec)` starts a hosted plugin TUI from a resolved core
  command spec. Local shell and plugin views hold a `Local` lease.

## Flow

1. The host checks the workspace subscription and opens the requested directory on its own
   filesystem. The kernel starts the command with `core::proc::pty::spawn`.
2. On Unix, local and hosted shells start in login mode. They use the shell for the current
   UID from the account database, with `$SHELL` and then `/bin/sh` as fallbacks. The child gets
   its selected shell in `SHELL`. Shells get the owner socket. Its process-session registry
   and env directory lookup use the host PTY ID. Plugin TUIs use their approved command environment.
3. Input and resize share one ordered queue. The viewer queues controls while the attachment is
   busy sending and discards pending controls when the attachment ends. The journal orders output
   and successful resizes. It feeds the host emulator before publishing each change.
   Subscribers read the same journal.
4. An attachment reads from its requested offset up to the journal's end at attachment time,
   receives `Ready`, then continues at the next offset. A drop leaves the process running.
   A new subscription in the same host boot can resume from the viewer's last applied change.
5. Child exit, an explicit close or host shutdown removes the run. Closing a local tab
   releases its lease and stops its PTY. Disabling, removing or approving a replacement
   plugin stops any superseded hosted TUIs.

## Gotchas

- IDs belong to the host boot and workspace. Keep the `HostedPty` with its workspace scope.
- The journal retains up to 8 MiB of output or 8,192 changes per PTY, whichever fills first.
  A request for an older offset is refused. The PTY and caught-up viewers keep running.
- The local view's document ID is independent of the ID used by the owner socket.
- Under `cfg(test)` or core's `e2e` feature, an executable `$SHELL` wins over the account's
  shell, so tests run a plain shell without the owner's rc files.

## Tests

`crates/kernel/src/calls.rs` connects two headless kernels and checks a scripted shell's
output, input bursts, resize, replay boundaries, offset refusal and close. `crates/kernel/src/pty.rs` checks
journal eviction, the Unix shell command and the hosted plugin's environment and exit.
`crates/core/src/os.rs` checks shell selection order with injected lookups.
`crates/app/tests/cli.rs` exercises authorization on the owner socket.
