# Several windows of one app, a workspace in each

Decided 2026-12-22 by the owner, who works with two workspaces of one machine on two monitors.

- One app and one process: one Dock icon, the same agents and settings. A window has its own workspace, screens, size and
  monitor, and comes back after a restart.
- Shift+Mod+N opens a window on a workspace that no window has, the list of workspaces one on the workspace chosen.
- Today shows the asks of every workspace, others with their name. A click opens the mission in its window. A notification
  comes once and leads to the right window.
- A workspace is open in one window. Opening it again brings that window forward.
- The current workspace becomes a property of the window from the first step of 0.11.0, long before the second window can
  be opened, so that screens are not rewritten twice.
- When the last window closes, agents go on: in the Dock on macOS; on Linux and Windows the app asks when agents work.

How it is built, since 0.11.3:

- What runs knows its window. `App::window_at_hand` names the window whose click, key, observer or task runs now;
  without one, the window last in front is meant. So `Workspace::get(cx)` stays the one way to ask, without a window as an
  argument.
- The kernel has one `Workspace` for each window (what is open in it) over shared `Sources` (repositories, missions,
  settings of every workspace). State of a window that is no view of its own stands in `kernel::own`. State keyed by a
  workspace, a mission or a chat needs no window, as a workspace is in one window.
- An action registered by a view runs in that view's window; one registered at the start runs in any.
- A window has a number, and what it keeps (`ui.json`) has that number in its key: its place, its workspace, its sizes. The
  first window has the plain key, which older versions read. A new window begins with what the first one has.
- When several windows come back, one on a workspace of another machine comes back there. One alone comes back on its last
  workspace of this computer, as before.

Rejected: a window as a client of a server process over a local socket (the owner took it for a second machine, and local
paths, terminals and alerts would have to be taught that it is not); one workspace in two windows.

Replaces "several workspaces shown at once" among the rejected in [workspaces](2026-11-18-workspaces.md).
