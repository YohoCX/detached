# Windows resumed

2026-12-16, the owner: "0.9.2 будет с виндовсом" (0.9.2 ships with Windows). This lifts the
[pause](2026-11-30-windows-paused.md).

- Check builds, tests and packages on `windows-latest` beside macOS and Linux; the release publishes
  `Detached-windows-x64-setup.exe` (NSIS, per user, unsigned) and `latest.json` names it for updates.
- win.yml is back as the Windows fix loop on `win/**`.
- The relay stays Linux's: `make check` leaves `detached-server` out on Windows.
- Still out: the WSL sandbox for untrusted Council runs, and Agent's native Windows and WSL jobs.
  docs/TECHDEBT.md's Windows section lists the rest.

Rejected: shipping 0.9.1 with Windows. The Windows build had not run since the pause and failed tests
in remote, pairing and paths, so 0.9.1 went out for macOS and Linux only.
