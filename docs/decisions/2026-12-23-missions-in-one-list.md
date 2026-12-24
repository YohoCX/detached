# Missions stand in one list that does not move

Decided 2026-12-23 by the owner, after using 0.11.0.

- The menu has one list of missions in a steady order: the newest first, or as the person dragged them. A change of state
  never moves a row; only its mark changes.
- States are a filter. Beside the title `Missions` stand the marks of Needs you, Working and Ready, each with its number.
  A click shows only those, a second click shows all.
- Under a filter a mission that no longer fits stays until the filter changes, so the one at hand does not go away.
- Chats begun without a mission stand after the missions, by their own names ([Home](2026-12-25-home.md)).
- Alt+Up and Alt+Down go by the rows that are seen.

Why: a mission changes its state many times an hour, so groups by state moved the very row the person worked with.

Replaces the four groups in the menu from [the look of 0.11.0](../LOOK.md). Home keeps its groups: it is
opened to see what waits.

Rejected: groups that wait before they move a row; the order of the last activity, which moves rows as well.
