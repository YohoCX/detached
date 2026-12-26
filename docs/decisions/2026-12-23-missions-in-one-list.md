# Missions stand in one list that does not move

Decided 2026-12-23 by the owner, after using 0.11.0.

- The menu has one list of missions without headings. First stand those that want the person or are ready, then those at
  work, then those that sleep (2026-12-25; until then a change of state never moved a row). Inside each of the three the
  order is steady: the newest first, or as the person dragged them.
- The open mission goes up when it wants the person, but down only once it is left, so the row at hand does not jump to and
  fro while its agent works.
- A second line says what goes on: what is asked, what is wrong, what the agent does now, or its last words; before it, how
  many tasks are done.
- States are a filter. Beside the title `Missions` stand the marks of Needs you, Working and Ready, each with its number.
  A click shows only those, a second click shows all.
- A filter shows only what fits it, so the rows agree with its number; the open mission is no exception (2026-12-25).
- Chats begun without a mission stand in the same three, after the missions, by their own names ([Home](2026-12-25-home.md)).
- Alt+Up and Alt+Down go by the rows that are seen.

Why: a mission changes its state many times an hour, so groups by state moved the very row the person worked with. A list
that never moved hid what waits among what sleeps.

Replaces the four groups in the menu from [the look of 0.11.0](../LOOK.md). Home keeps its groups: it is
opened to see what waits.

Rejected: groups under headings; the order of the last activity, which moves rows at every message.
