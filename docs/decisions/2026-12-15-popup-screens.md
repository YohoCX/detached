# Popup screens, the conductor board, places and port forwards

2026-12-15, decided with the owner.

- **Popup screens.** Views that were tabs, lenses and drawers open as one keyboard-driven overlay shell
  (`ui::screen`): a list with the selected row's detail, sections, a filter and a pinned footer of
  actions with their keys. One key contract everywhere: j/k and arrows move, Enter opens, Shift+Enter
  opens as a dock tab, Space peeks, → drills in, ← and Backspace on an empty filter go back, Esc
  closes the whole layer ([stillness](2026-11-27-design-stillness.md)).
- **Room screens.** The session room's lens tabs leave: Changes, Preview, Council & CI and
  Processes & Files are screens on Mod+3…6 and leader letters; Events is Mod+8.
- **The board.** The room shows the conductor column and a workers board with lanes Planned, Working,
  Needs you and Done; Planned lists approved assignments not launched yet. The board replaces the chat
  header's Workers drawer; the Workers button and Mod+7 focus it. Amends
  [session navigation](2026-12-09-session-navigation.md).
- **The right rail** is hidden by default: Events go to Mod+8, Processes to Mod+6, Working now to the
  room. Dock apps (Events, Processes, Council, MRs, Pipelines) stay next to their screens for now.
- **Places** (Mod+O): machine → workspaces → sessions, every paired host listing its workspaces even
  when inactive. A workspace switch lands on Overview. A `machine / workspace` pill replaces the host
  chip and the workspace widget. Amends [remote UI](2026-11-30-remote-ui.md). On Linux Ctrl+Shift+C
  no longer opens Connect (it is Copy by habit); `c` in Places does.
- **Nothing is out of reach.** Every surface with actions is header, scrolling body and pinned footer,
  and every floating surface caps its height at the viewport.
- **Port forwards.** Any loopback port of the host, below 1024 included, can be forwarded to the
  desktop's loopback; the host's LAN addresses cannot. Saved forwards come back at startup. When a
  process becomes ready, a toast offers to forward its port.
- **Browser.** It starts on Node, Playwright MCP and Chromium; a native CDP client comes later.

Rejected: Esc clearing the filter first (Backspace does it, Esc stays "close"); retiring the dock
apps now; forwarding LAN addresses of the host.
