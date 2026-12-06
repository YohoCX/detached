# Remote: one host process, iroh through a relay

Superseded in part by [2026-11-30-remote-full-access.md](2026-11-30-remote-full-access.md) (the terminal over the link, pairing from any client) and [2026-12-01-remote-paths.md](2026-12-01-remote-paths.md) (a list of relays).

2026-11-27, the owner.

- One process per data directory. At home Detached runs without a window under `systemd --user`;
  launching `detached` there hands off over the owner socket and the running process opens the
  window. No separate server binary and no second kernel.
- Transport: iroh. The relay carries ciphertext only; agents, logins and secrets stay at home, so
  a VPS relay does not meet Claude's region checks. QUIC is blocked in Uzbekistan, so the relay
  path is a WebSocket over TLS on TCP 443, and a direct path is used when it gets through.
- The device key is its iroh endpoint id. Every paired device is told of a new one; revoking
  closes its links at once.
- The home keyring: `loginctl enable-linger` and a store key that needs no unlocked Secret Service.

Rejected: a separate `detached-server` app binary (gpui-kit links X11 and Wayland into every
binary of `crates/app`); our own WSS relay with Noise (whatever blocks iroh's relay blocks it too);
ssh as the transport for chats (keys and configs on every device, no phone).
