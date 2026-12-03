# Stale docs leave Needs you

2026-12-03, decided by the owner.

- A stale doc (a module doc older than the code it covers) shows only on the Docs page, marked
  possibly stale. It is no longer a Needs you entry, a Cmd+J sheet card, a right-rail event, an
  event popover, a HUD item or a notification, and the Update doc / Ignore actions there are gone.
- A client still decodes and drops the stale-doc rows an older host sends.

Why: noise. Most commits touch some covered file, so stale docs crowded out the asks and fixes
that really need the owner ("заебало").

Rejected: a setting to toggle stale docs in Needs you; nobody asked for it, and the Docs page
already shows staleness where docs are read.
