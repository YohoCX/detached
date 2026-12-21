# A Windows arm in the default keymap

2026-12-20, after [the keymap decision](2026-12-15-keymap.md).

- The default keymap has a Windows arm with no Ctrl+Alt chords, which AltGr produces on many
  layouts; a test fails on a default chord that collides there.
- The legacy chords kept for one release, the reserved `vcs.rollback`, and the duplicate actions
  `panel.chats`, `panel.compare` and `panel.projectTab` are gone. macOS has a Plugins menu.
- Ctrl chords under a non-Latin layout send the physical key (Ctrl-т is Ctrl-n), and the terminal
  speaks the Kitty keyboard protocol when a program asks.

Why: AltGr chords made typing characters fire actions on Windows.

Rejected: Windows sharing the Linux chords, as before.
