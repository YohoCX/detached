# Remote: one host process, iroh with a relay on the owner's VPS, every client equal

2026-11-27, the owner. Supersedes in part [2026-11-23](2026-11-23-remote.md): the transport, the relay and where
pairing happens. Plan: [PLAN-REMOTE.md](../../PLAN-REMOTE.md).

## Decided

- **One process per data directory.** At home Detached runs without a window under `systemd --user`
  (`App::request_windowing`); launching `detached` there hands off over the owner socket and the running process
  opens the window. No separate server binary and no second kernel.
- **Transport: iroh.** The owner's existing VPS runs `iroh-relay` on TCP 443 with a domain and a certificate. It
  carries ciphertext only; agents, logins and secrets stay at home, so the 2026-11-24 reason against a VPS (Claude's
  region checks) does not apply. QUIC is blocked in Uzbekistan: iroh's relay path is a WebSocket over TLS, and a
  direct path is used only when it gets through.
- **ssh stays for the terminal on the host only** (`ssh -t home tmux`), not for chats.
- **Every paired client is equal**, a phone included. What changes access itself (pairing, the remote switch, env
  values out, credentials, updating the host) is done at home only, from the window or the host's TTY.
- **Pairing** confirms the device's iroh endpoint id in the home window or on the host's TTY; the endpoint id is the
  device key (no separate key). Every paired device is told of a new one; revoking closes its links at once.
- **The keyring at home** (default until spike B says otherwise): `loginctl enable-linger` and a store key that does
  not need an unlocked Secret Service.

## Rejected

- **A separate `detached-server` binary**: gpui-kit links X11 and Wayland into every binary of `crates/app`, and one
  process with `request_windowing` does the job.
- **Our own WSS relay with Noise**: on the wire it looks like iroh's relay, so whatever blocks one blocks the other.
  The fallback is ssh to the VPS on 443 with a reverse tunnel, written down, not built.
- **ssh as the transport for chats**: keys and configs on every device, and no phone.
