# Remote: full access over iroh, the host's terminal included

2026-11-30, the owner ("я за то чтобы иметь полный доступ, и терминал полностью подключать"; "iroh внутри детачед и
отдельный сервер как маршрутизатор удобнее"). Supersedes in part [2026-11-23](2026-11-23-remote.md) and
[2026-11-27](2026-11-27-remote-transport.md): what a paired device may do, and the terminal over ssh. Plan:
[PLAN-REMOTE.md](../../PLAN-REMOTE.md).

## Decided

- **A paired device is the owner at the home machine.** Everything the home window does works remotely:
  - chats, asks and new missions;
  - git (status, diffs, commits, switch, pull, stash, worktrees);
  - files (read, edit, save);
  - Council, the plan loop and processes;
  - MRs and pipelines;
  - Settings;
  - the host's terminal.
- **Home only** (the window or the host's TTY): pairing a device, revoking one, the remote switch, updating the
  host. Env values and credentials are no longer home-only: the full terminal reads them anyway, so the limit would be
  for show; the guard is the pairing.
- **The host's terminal runs over the same link:** a PTY stream per tab, drawn on the client by libghostty-vt.
  - Tabs live on the host and survive a drop; a reconnect gets the screen.
  - No ssh or tmux for it.
  - The Mac's own terminal tabs stay local.
- **Transport: iroh inside Detached, `iroh-relay` on the owner's server as the router.**
  - The direct UDP path is preferred: hole-punched peer to peer, the fastest.
  - The relay (WSS on TCP 443) is the guaranteed fallback when UDP or QUIC is blocked.
  - The endpoint id stays the device key.
  - The relay should sit near home and office, since a relayed keystroke pays the round trip to it.
- **One layer, not per-feature routing.**
  - Calls to `core::api` go to the host by name with serde arguments, streams and cancel.
  - The kernel's live entities (sessions, Activity, Waiting, processes, Council, the loop) are mirrors on the client.
  - Views do not change: in a host workspace they read mirrors.
  - The host is a workspace of its own in the switcher.

## Rejected

- **Our own private network** (Tailscale clients with Headscale and DERP on the server), with Detached connecting to
  an address over TCP. It needs no transport code and opens every port of the home machine, but it puts a daemon on
  every device. The owner prefers the link inside Detached with the server as its router.
- **Screen streaming** (RustDesk, Sunshine, VNC): lag and blur over a relay, no native app.
- **A remote window** (waypipe, X11): no Wayland on macOS, GPUI on Vulkan.
- **Core on the host, kernel on the Mac** (the VS Code Remote shape): sessions would die while the Mac sleeps.
- **ssh for the terminal** and the ssh reverse tunnel as the fallback.
- **Home-only env values and credentials.**
