# crates/app/src/terminal

## Purpose

The terminal view renders libghostty-vt cells for a local shell, a plugin TUI or a hosted PTY.
Hosted views hold their emulator and scrollback across link drops.

## Public API

- `Session::attach_hosted(cwd, scope, pty, cx)` creates a view of an existing host PTY.
- `Session::host_status()` gives the status shown while hosted input is paused.
- `terminal::register(cx)` installs the Ghostty emulator factory on the owning kernel.

## Flow

1. The host applies output and resize events as they occur. Its Ghostty instance sends VT
   replies directly to the PTY, including when the app has no window.
2. The viewer starts from the standard grid. It applies each output and resize in order and
   records the next offset after applying a batch. The renderer resolves colors using its theme.
3. On link loss the viewer keeps its screen and pauses input. It reattaches at its saved offset,
   suppresses clipboard writes during catch-up and enables input after applying the replay boundary.
4. Local layout changes request sizes on an active attachment. The viewer changes its VT grid
   when the host publishes the resize. Clipboard writes from live output still reach the viewer.

## Gotchas

- A replay gap or changed host boot leaves the last visible screen and reports why input is
  unavailable. The host keeps a bounded journal. See [Host terminals](../../kernel/src/pty.md).
- The hosted viewer has no VT reply callback. Terminal queries have a single responder.

## Tests

`crates/app/tests/terminal.rs` compares an uninterrupted headless view, a resumed view and a fresh
view of the same shell. It checks the cursor, modes, both screens, scrollback, resize, host VT replies,
clipboard suppression and paused input. It also covers local resize, scrollback and tab exit.
