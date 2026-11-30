# Host terminals

## Purpose

The kernel owns live shell and plugin PTYs. An attached client sends input and size changes
and receives live bytes. Several clients can attach to the same hosted PTY.

## Public API

- `Scope::open_pty(cx, cwd)` starts a shell in a host workspace and returns its `HostedPty`.
- `Scope::attach_pty(cx, pty)` opens a `PtyLink` on the current subscription. Use
  `PtyLink::send` for input and resize and `PtyLink::recv` for output and exit.
- `Scope::close_pty(cx, pty)` explicitly stops the process by ID.
- `Ptys::open_plugin(workspace, spec)` starts a hosted plugin TUI from a resolved core
  command spec. Local shell and plugin views hold a `Local` lease.

## Flow

1. The host checks the workspace subscription and opens the requested directory on its own
   filesystem. The kernel starts the command with `core::proc::pty::spawn`.
2. Shells get the F2 owner socket. Its process-session registry and env directory lookup use
   the host PTY ID. Plugin TUIs use their approved command environment.
3. Input and resize share one ordered queue. The reader drains the PTY into its live
   subscribers. Each subscriber has its own bounded output queue.
4. Dropping an attachment or its workspace subscription leaves the process and size in the
   registry. The same PTY ID can be attached on a new subscription in that host boot.
5. Child exit, an explicit close or host shutdown removes the run. Closing a local tab
   releases its lease and stops its PTY.

## Gotchas

- IDs belong to the host boot and workspace. Keep the `HostedPty` with its workspace scope.
- Attach starts at live output. A reader that falls behind loses its attachment.
- The local view's document ID is independent of the ID used by the owner socket.

## Tests

`crates/kernel/src/calls.rs` connects two headless kernels and checks a scripted shell's
output, resize, disconnect, reattach and close. `crates/kernel/src/pty.rs` checks the hosted
plugin's environment and exit. `crates/app/tests/terminal.rs` checks that a local tab releases
its PTY even when the shell ignores hangup. `crates/app/tests/cli.rs` exercises authorization
on the owner socket.
