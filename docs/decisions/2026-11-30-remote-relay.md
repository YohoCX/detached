# Remote: no central service, relays of the user's choosing, `detached-server`

Superseded in part by [2026-12-01-remote-paths.md](2026-12-01-remote-paths.md): relays are a list, measured and the fastest used, not one choice.

2026-11-30, the owner: "I mean users; the project is open source."

- The project runs no central service: each user has their own host, devices and pairing by
  invitation; no accounts, no shared database, no server of ours. A client lists its paired hosts
  in the workspace switcher and reaches one by its endpoint id through the invitation's relay.
- Relays: n0's public relays by default, the user's own `detached-server`s, or none (LAN or a
  public IP, direct only).
- `detached-server` is an official package around `iroh-relay`, a Docker image and a `.deb` from
  the same release: one command, TCP 443, its own Let's Encrypt certificate. It admits only the
  host's devices, pairing with the host like a device; the host keeps its allowlist in step. It
  sees ciphertext only: the allowlist guards its bandwidth, not secrecy.

Rejected: a `detached-server` with accounts and a device directory (a database, passwords and a
point of attack, while a login still needs the device confirmed); the owner's VPS as a public
relay for all users.
