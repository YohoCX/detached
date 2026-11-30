# Remote: no central service, a relay of the user's choosing, `detached-server`

2026-11-30, the owner ("я имею ввиду пользователи, проект же опенсоурс"; "да, записывай"). Builds on
[2026-11-30-remote-full-access](2026-11-30-remote-full-access.md). Plan: [PLAN-REMOTE.md](../../PLAN-REMOTE.md).

## Decided

- **The project runs no central service.** Each user has their own host, devices and pairing by invitation; no
  accounts, no shared database, no server of ours. A client lists the hosts it paired with in the workspace switcher
  and reaches one by its endpoint id through the relay named in the invitation.
- **The relay is the user's choice, in Settings › Remote:**
  - **n0's public relays**, the default: works with no setup;
  - **their own `detached-server`**: the owner's VPS is one such instance;
  - **none**: LAN or a public IP, direct only.
- **`detached-server` is an official package around `iroh-relay`**, a Docker image and a `.deb` from the same release:
  - one command, TCP 443, a Let's Encrypt certificate of its own;
  - closed to strangers by default: it admits the keys of the host's devices only;
  - it pairs with the host like a device, and the host keeps its allowlist in step with every pairing and revocation;
  - it sees ciphertext only: the allowlist guards its bandwidth, not secrecy.
- **It ships with R1**, since the owner works through his own relay.

## Rejected

- **A `detached-server` with accounts and a device directory** (the RustDesk, Parsec or Tailscale control-plane
  shape): a login still needs the device confirmed, and the server becomes the thing that decides whose device is
  whose, a point of attack and of failure, with a database, passwords and backups to keep.
- **The owner's VPS as a public relay for all users**: his bandwidth, bill and liability, and a service the project
  would have to keep up.
