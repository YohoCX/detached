# An agent's commands end with its session on Linux and macOS

Decided 2026-12-21.

- Linux and WSL: the supervisor is a child subreaper (`PR_SET_CHILD_SUBREAPER`), so a command that
  starts its own session and loses its parent is adopted and ended at cleanup.
- macOS: the leash watches known PIDs' forks through kqueue `EVFILT_PROC`, registered before it scans
  children, so launchd cannot adopt a descendant unseen.
- Windows: [its own decision](2026-12-21-windows-stop.md).

Rejected: once-a-second sampling alone, which misses short-lived forks and reuses PIDs.
