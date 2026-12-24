# Several windows of one app, a workspace in each

Decided 2026-12-22 by the owner, who works with two workspaces of one machine on two monitors.

- One app and one process: one Dock icon, the same agents and settings. A window has its own workspace, screens, size and
  monitor, and comes back after a restart.
- Of this 0.11.0 has the window that opens where it was left; the second window is not built yet
  ([backlog](../BACKLOG.md)). Shift+Mod+N opens it.
- Today shows the asks of every workspace, others with their name. A click opens the mission in its window. A notification
  comes once and leads to the right window.
- A workspace is open in one window. Opening it again brings that window forward.
- The current workspace becomes a property of the window from the first step of 0.11.0, long before the second window can
  be opened, so that screens are not rewritten twice.
- When the last window closes, agents go on: in the Dock on macOS; on Linux and Windows the app asks when agents work.

Rejected: a window as a client of a server process over a local socket (the owner took it for a second machine, and local
paths, terminals and alerts would have to be taught that it is not); one workspace in two windows.

Replaces "several workspaces shown at once" among the rejected in [workspaces](2026-11-18-workspaces.md).
