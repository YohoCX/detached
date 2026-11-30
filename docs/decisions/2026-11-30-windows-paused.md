# Windows support paused

2026-11-30, the owner: "можем отказаться от поддержки виндовс, слишком тяжело и сложно пока что, код просто оставить
… как tech_debt, и возможно в будущем продолжим".

## Decided

- Detached ships for macOS and Linux. No Windows job in Check, Agent or Release, no Windows package, no Windows
  entry in `latest.json`; win.yml and Agent's WSL jobs are gone. 0.7.2 is the last Windows package.
- The Windows code stays where it is, behind `cfg(windows)`: core's `os`, `processes`, `proc`, `owner`, the app's
  `owner` and `files::markdown`, `crates/app/build.rs`, `windows-sys` in core's manifest, the NSIS branch of
  `scripts/package.sh` and the WSL pass of `scripts/agent-ci.sh`. It is neither built nor tested and gets no new
  code; docs/TECHDEBT.md's "Windows, paused" section holds its known debts.
- Resuming starts with `cargo check --target x86_64-pc-windows-msvc`, the Windows rows of TECHDEBT, and the CI jobs
  from git history (`git log -- .github/workflows/win.yml`).

## Why

The Windows paths (ConPTY, named-pipe owner socket, WSL for agents and the Council sandbox) cost a large share of the
work and CI time for a platform nobody uses yet; 0.8.0's design, missions and remote are for macOS and the home
Linux host.

## Rejected

- **Moving the Windows code into a crate of its own:** it is about 80 small `cfg(windows)` branches inside core
  modules, not a layer; pulling them out means a platform trait through `proc`, `processes` and `owner` for code
  that is not built anyway.
- **Deleting it:** the owner may resume, and git history alone is harder to pick up than code in place.
