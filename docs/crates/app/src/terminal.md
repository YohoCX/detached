---
checked: 2026-12-02
---
# crates/app/src/terminal

## Purpose

The terminal view renders libghostty-vt cells for a local shell, a plugin TUI or a hosted PTY.
Hosted views hold their emulator and scrollback across link drops.

## Public API

- `Session::attach_hosted(cwd, scope, pty, cx)` creates a view of an existing host PTY.
- `Session::host_target()` gives the captured scope and PTY of a hosted view.
- `Session::host_status()` gives the status shown while hosted input is paused.
- `terminal::register(cx)` installs the Ghostty emulator factory on the owning kernel.

## Flow

1. In a host workspace, the dock's `+` offers a shell on the host and a local shell in the same
   tab strip. `Cmd+T` starts a new host shell in the current checkout, the host workspace's first
   folder, or the host user's home. `Cmd+Shift+T` starts a local shell. From a host workspace,
   the local shell uses the last local workspace's folder or the local home directory.
   A local tab uses the selected shell's basename until the shell supplies a title.
2. The host applies output and resize events as they occur. Its Ghostty instance sends VT
   replies directly to the PTY, including when the app has no window.
3. The viewer starts from the standard grid. It applies each output and resize in order and
   records the next offset after applying a batch. The renderer resolves colors using its theme.
4. Host tabs show the host name and PTY number, with an amber dot above 250 ms. The terminal
   header shows the link path and measured latency when available. On link loss the viewer keeps
   its screen and shows that input is paused. It reattaches at its saved offset, suppresses
   clipboard writes during catch-up and enables input after applying the replay boundary.
5. The appearance text size sets the font and cell dimensions. The viewport and cells determine
   the PTY size for local and hosted shells. A hosted viewer changes its VT grid when the host
   publishes the resize. Clipboard writes from live output still reach the viewer.

## Gotchas

- A replay gap or changed host boot leaves the last visible screen and reports why input is
  unavailable. The host keeps a bounded journal. See [Host terminals](../../kernel/src/pty.md).
- The hosted viewer has no VT reply callback. Terminal queries have a single responder.

## Tests

`crates/app/tests/terminal.rs` compares an uninterrupted headless view, a resumed view and a fresh
view of the same shell. The harness opens host and local tabs together, switches focus, and types
during a simulated drop. It checks the cursor, modes, both screens, scrollback, resize, host VT
replies, clipboard suppression, dropped input and tab exit.
On Unix it also checks `SHELL` in local and hosted tabs and the local default title.
