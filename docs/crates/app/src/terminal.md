---
checked: 2026-12-07
---
# crates/app/src/terminal

## Purpose

Terminal tabs drawing libghostty-vt cells for a local shell, a plugin TUI or a host PTY. A hosted
view keeps its emulator and scrollback across link drops.

## Public API

- `terminal::register(cx)` installs the Ghostty emulator on `Ptys`, the `terminal` doc kind and
  the `panel.terminal` / `panel.terminalLocal` actions.
- `Session::attach_hosted(cwd, scope, pty, cx)` views a host PTY; `host_target()` gives its scope
  and PTY, `host_status()` why its input is paused.

## Flow

1. Cmd+T in a local workspace opens or focuses the bottom terminal; in a host workspace it starts
   a host shell in the current checkout, the first folder or the host home. Cmd+Shift+T starts a
   local shell in the bound repo, the last local workspace's folder or home.
2. A host workspace's `+` menu offers both in one tab strip. A local tab shows the shell's
   basename until the shell sets a title.
3. The host's own Ghostty instance applies output and resizes as they happen and answers VT
   queries to the PTY, window or not.
4. The viewer attaches at an offset, applies events in order and keeps the next offset. Input is
   enabled at the replay boundary; clipboard writes are suppressed while replaying.
5. On link loss it keeps the screen, shows that input is paused and reattaches every second.
6. The tab badge shows host and `PTY #n`, with a wait dot over 250 ms latency; a header line shows
   the PTY and link.
7. Text size sets font and cells; the viewport sets the PTY size. A hosted view changes its grid
   only when the host publishes the resize.

## Gotchas

- A replay gap or changed host boot stops reattaching and keeps the last screen with the reason.
  See [Host terminals](../../kernel/src/pty.md).
- The hosted viewer has no VT reply callback: the host is the only responder.
- Only the chords in `PASS` leave a terminal; every other key goes to the shell.

## Tests

`crates/app/tests/terminal.rs`; `host_and_local_tabs_switch_and_the_host_screen_resumes_without_replay`
compares resumed and fresh views and covers typing during a drop, host VT replies and clipboard
suppression. Run `make ui-test t=terminal`.
