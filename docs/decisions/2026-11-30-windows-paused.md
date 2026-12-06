# Windows support paused

2026-11-30, the owner: "we can drop Windows support, too heavy for now; keep the code as tech debt,
and maybe continue later".

- Detached ships for macOS and Linux: no Windows CI, package or `latest.json` entry. 0.7.2 is the
  last Windows package.
- The Windows code stays behind `cfg(windows)`, neither built nor tested, and gets no new code;
  docs/TECHDEBT.md's "Windows, paused" section lists where it is and its known debts.
- Resuming starts with `cargo check --target x86_64-pc-windows-msvc`, those rows, and the CI jobs
  from git history (`git log -- .github/workflows/win.yml`).
- Why: ConPTY, the named-pipe owner socket and WSL for agents and the Council sandbox cost a large
  share of the work and CI time for a platform nobody used yet.

Rejected: moving the Windows code into a crate of its own (about 80 small branches inside core
modules, which would need a platform trait for code that is not built); deleting it.
