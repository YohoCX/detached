# Design: "Stillness" approved as drawn, popups in the window, one native HUD

2026-11-27, the owner: the canvas approved, its open questions left to the agent. The look is replaced
by [Graphite](2026-12-22-graphite-and-grounds.md); its canvases are deleted.

- Stillness: monochrome at rest, color only for a signal (amber waits for you, green ready to
  accept, red failure). Cards have no border and no colored stripe: a card is a step of background
  tone, a signal is a dot. A selected or focused item is the `selected` background with a thin
  ring all round. One monochrome pill is the primary action; secondary actions are ghost.
- Stillness is the default theme; the bundled themes stay and take the same tokens.
- Shell: the left rail as drawn ([its form is the owner's](2026-12-03-rail-manual.md)); the file
  tree opens with ⌘1; ⌘K is a modal overlay.
- Review queue: A merges at once for one repo; over several repos it asks for a second ↵.
- Popups: one layer at a time (a new one replaces, Back returns), each closed by Esc, a click
  outside, its × and its trigger key; focus returns to the trigger; 120–160 ms, no bounce; a scrim
  only under sheets. In the window: the mission peek and the ask sheet as centered sheets, Quick
  Look on Space, the event popover, action toasts (failures stay until dismissed).
- Native: the "Needs you" HUD, a non-activating pop-up window for every waiting kind, with an off
  switch; on Linux Wayland the system notification and the ⌘J sheet instead. "Ready to accept"
  and failures also notify the system when Detached is not in front.

Rejected: outlined cards and colored side stripes, a side stripe for the selected item too; a
right-side slide-over for the mission peek; a floating mini monitor and a global dispatch hotkey
(GPUI has no tray or global hotkey; the HUD and the Dock badge cover being away).
