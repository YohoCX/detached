---
checked: 2026-12-25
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
   a host shell. Both open in the nearest folder that holds the mission's checkouts, or the
   workspace's main ones on Home (`terminal/place.rs`). Cmd+Shift+T starts a local shell there, from
   a host workspace in the last local workspace's folder or home.
2. The strip's `+` is a menu of that folder and each repository, on a host workspace with the local
   terminal too; one repository opens at once. A tab says the program in front, or its folder: by the
   shell's marks, else by what its machine tells (`Shell::work`), also before it is first opened.
   Closing it asks about a program in front and about a job in the background.
3. The host's own Ghostty instance applies output and resizes as they happen and answers VT
   queries to the PTY, window or not.
4. The viewer attaches at an offset, applies events in order and keeps the next offset. Input is
   enabled at the replay boundary, and what was typed before the first one (`Hosted::held`) goes
   then; clipboard writes are suppressed while replaying.
5. On link loss it keeps the screen, shows that input is paused and reattaches every second.
6. The tab badge shows host and `PTY #n`, with a wait dot over 250 ms latency; a header line shows
   the PTY and link.
7. Text size sets font and cells; the viewport sets the PTY size. A hosted view changes its grid
   only when the host publishes the resize.

## Gotchas

- A replay gap or changed host boot stops reattaching and keeps the last screen with the reason and
  `New terminal`. See [Host terminals](../../kernel/src/pty.md).
- A tab of a host saves the `HostedPty` in its document, so after a restart it attaches to the same
  shell, from its first kept output.
- The hosted viewer has no VT reply callback: the host is the only responder.
- Blocks, lines and Powerline marks (`terminal/shapes.rs`) and the ground of cells are painted under
  the text to whole device pixels; the font draws the rest. The row keeps every character.
- Only the chords in `PASS` leave a terminal; every other key goes to the shell.

## Tests

`crates/app/tests/person/shells.rs` and `person/terminals.rs`: work in terminals here and on another
machine, over a broken line and a restart. `crates/app/tests/terminal.rs`: drawing, input methods and
replies to programs. The self-test of `crates/app/tests/drive.rs` looks for gaps in a picture of full
blocks. Run `cargo test --workspace --test person -- shells:: terminals::`.
