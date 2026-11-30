# Design: "Stillness" approved as drawn, popups in the window, one native HUD

2026-11-27, the owner ("дизайн как первая версия, апрув даю тебе": the canvas approved, the open questions left to
the agent). Plan: [PLAN-0.8.0.md](../../PLAN-0.8.0.md), phase 2. Canvases: the shell
https://claude.ai/artifact/1GetG2KoxwiePBpdmno9M9, the popups https://claude.ai/artifact/U9JMDkKtjY9Gr3BYhyS1KJ;
copies in docs/design/ on the 080/design branch.

## Decided

- **Stillness:** monochrome at rest, color only for a signal (amber waits for you or a stale doc, green ready to
  accept, red failure). Cards have no border and no colored stripe: a card is a step of background tone, a signal is
  a dot. A selected or focused item is the `selected` background with a plain thin ring all round, never a
  side stripe. One monochrome pill is the primary action; secondary actions are ghost.
- **Stillness is the default theme;** the bundled themes stay selectable and take the same tokens (spacing, radius,
  type, `syntax`).
- **Shell:** the left rail as drawn; inside a session it shrinks to a slim rail and the file tree opens with ⌘1.
  The session room's left column stacks turns, group and commits. ⌘K stays a modal overlay; Overview shows its bar
  as the trigger.
- **Review queue:** A merges at once for one repo; over several repos A asks for a second ↵.
- **Popups:** one layer at a time (a new one replaces, Back returns); each closes by Esc, a click outside, its ×,
  and its trigger key; focus returns to the trigger; 120–160 ms, no bounce; a scrim only under sheets.
  - in-window (D3): the mission peek and the ask sheet as centered sheets, Quick Look on Space, the event popover,
    action toasts (failures stay until dismissed);
  - native (M9): the "Needs you" HUD, a non-activating `WindowKind::PopUp`, for every waiting kind, with an off
    switch; on Linux Wayland the system notification and the ⌘J sheet instead.
  - Toasts for "ready to accept" and failures also go to the system notification when Detached is not in front.

## Rejected

- **Outlined cards and colored side stripes:** the owner rejected them on the first canvas; a side stripe for
  the selected rail item or row too (a plain ring instead).
- **A right-side slide-over for the mission peek:** the owner asked for it centered.
- **The floating mini monitor and the global dispatch hotkey** in 0.8.0: no tray or global hotkey in GPUI; the HUD
  and the Dock badge cover being away.
