# Closing a terminal tab ends its shell and its broker

Decided 2026-12-21, after a closed tab's `--pty-broker` outlived it with an inherited lock.

- Closing a local terminal tab ends its shell and its PTY broker; quitting or a crash of the app keeps
  them, so the next start reattaches.
- A broker whose directory is gone exits, and it closes descriptors it inherited at start.

Rejected: detaching on close and leaving the broker to time out.
