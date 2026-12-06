# Remote: full access over iroh, the host's terminal included

2026-11-30, the owner: "full access, and the terminal fully connected"; "iroh inside Detached and a
separate server as the router".

- A paired device is the owner at the home machine: chats, asks and missions, git, files, Council,
  the plan loop, processes, MRs and pipelines, Settings and the host's terminal.
- Every client is equal, the home window included (one more client of the windowless host):
  pairing, revoking, the remote switch and updating the host too.
  - Pairing starts from an invitation on any paired client and ends with the new device's key
    confirmed there; every client is told at once.
  - Turning remote off or updating the host from a remote client asks first, since it cuts that
    client off until systemd restarts the host.
  - Recovery: the host's TTY (`detached-cli pair`, `detached-cli revoke`) works without any paired
    device, so a lost or hostile device never locks the owner out.
  - The full terminal reads env values and credentials anyway, so they get no limit; the guard is
    the pairing.
- The host's terminal runs over the same link: a PTY stream per tab, drawn on the client by
  libghostty-vt. Tabs live on the host and survive a drop; a reconnect gets the screen. The Mac's
  own terminal tabs stay local.
- Transport: iroh inside Detached, a relay as the router. The direct UDP path is preferred; the
  relay is the fallback when UDP or QUIC is blocked, and should sit near both ends.
- One layer: calls to `core::api` go to the host by name with serde arguments, streams and cancel;
  the kernel's live entities are mirrors on the client; views do not change. The host is a
  workspace of its own in the switcher.

Rejected: a private network (Tailscale with Headscale and DERP), a daemon on every device; screen
streaming (lag and blur over a relay); a remote window (waypipe, X11); core on the host and kernel
on the Mac (sessions would die while the Mac sleeps); ssh for the terminal; home-only pairing,
revocation, switch, update, env values and credentials.
