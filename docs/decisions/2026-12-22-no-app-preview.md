# The running app opens in the person's own browser

Decided 2026-12-22 by the owner.

- Detached shows no web page inside itself. A process that listens, and a shared service with a port, have
  "Open in browser"; one on another machine is forwarded first.
- Markdown and images stay in Files, drawn by GPUI. In the new design Preview is not a tool of its own.

Why: a page inside the app would look worse than in the browser a person already has, for a lot of
work and memory.

Rejected: headless Chromium drawn as frames in GPUI (60 frames a second, 6 to 15 ms from a key to a frame,
but about 1 GB for one page and a browser to find or download); the system's web view (sits over the
app's menus, no Wayland, a different engine on each OS); a bundled Chromium.
