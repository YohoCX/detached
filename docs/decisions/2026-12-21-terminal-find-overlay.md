# The terminal's find bar overlays the viewport

Decided 2026-12-21, after Find on Windows counted one match where there were two.

- The find bar is an absolute overlay inside the terminal viewport, so opening Find never resizes the
  PTY. Its width is the theme token `terminal::find_width`.

Why: a resize makes ConPTY redraw and drop the scrollback that Find searches.

Rejected: a find row above the terminal that takes its height.
