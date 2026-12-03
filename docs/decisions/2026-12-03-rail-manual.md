# The rail's form is the owner's choice, missions without repos are listed

2026-12-03, the owner's conductor, from the navigation review (the owner can change it). Bends
[2026-11-27-design-stillness.md](2026-11-27-design-stillness.md) and
[2026-11-27-missions.md](2026-11-27-missions.md).

## Decided

- **The left rail no longer shrinks on its own** when a session opens. Full or slim is the owner's
  choice by ⌘2, one `shell.left` key in `ui_state` for every screen; below the narrow width it starts
  slim, under its own key.
- **The slim rail has Main checkouts**, a home button above the sessions' letters.
- **A mission without repos is listed** in the rail, the slim rail, ⌘⌥[ ], Overview's cards and ⌘K like
  any session, its row reading "No repos"; inside it the rail selects the mission, not Chats.
- Main's room tab is **Checkouts**, so it no longer reads like the Overview screen.

## Why

The slim rail hid the map of sessions exactly when the owner was inside one, and a mission left by
its tab could only be found again through ⌘K.

## Rejected

- Keeping the automatic slim rail and adding the missions to it: the map still disappears.
