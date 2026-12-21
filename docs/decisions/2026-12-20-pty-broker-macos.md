# Terminals survive a crash or update on macOS

2026-12-20.

- The `--pty-broker` that keeps terminals alive across an app crash or update runs on macOS too, in
  its own session (`core::os::detach_session`); Linux keeps `systemd-run --user --scope` when
  available.
- Socket paths fit macOS's 104-byte `sun_path`; accepted sockets are made blocking, since macOS
  hands them out nonblocking like their listener (2026-12-21).

Why: Linux terminals already survived a crash or update; on macOS they died with the app.

Rejected: nothing else was weighed; the Linux broker was reused.
