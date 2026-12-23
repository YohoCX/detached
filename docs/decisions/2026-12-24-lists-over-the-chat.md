# Lists open over the chat again

Decided 2026-12-24 by the owner.

- Merge requests, Pipelines, Issues, Ports, Docs, Processes and Usage open in a float over the window when a
  mission is open, on its repositories with `All` beside, by their keys, the leader card or the palette.
  Without a mission they open as a page.
- One mechanism serves them all (`pages::over`), reusing the same kept view as the page, so filter, place and
  scroll stay until the app ends or the workspace changes. `Open as a page` and the left menu open the page.
- Esc, the same key or an outside click closes the float and returns focus to the message box; inner fields
  with text, menus and forms take Esc first.
- Rows that open another view (a job's log, a merge request, an issue) drill in inside the float with Left,
  Mod+[ and a Back button. Opening a mission or a file closes the float.
- One size for all of them: 78% by 82% of the window, clamped between 720×480 and 1240×900, filling the whole
  window when smaller than the least.

Why: the owner wants to check a pipeline, merge request, issue or port without leaving the mission's chat.

Replaces for these seven pages the rule in [the frame and keys](2026-12-22-frame-and-keys.md) that their keys
open full pages.

Rejected: separate popup implementations per list (duplicates state and diverges from the pages); returning to
`Open as a dock tab` (the mission keeps its single panel).
