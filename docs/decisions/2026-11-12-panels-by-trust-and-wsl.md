# Council isolates by trust; agents keep the shell

Superseded in part by [2026-11-12-orchestrator-mode.md](2026-11-12-orchestrator-mode.md) and [2026-11-12-untrusted-read-only.md](2026-11-12-untrusted-read-only.md) (where trust comes from, and the read-only review), and by [2026-11-30-windows-paused.md](2026-11-30-windows-paused.md) (the WSL2 part).

2026-11-12, the owner, options E and F of the Windows choice.

- Every agent and Council participant keeps its terminal on every OS. Host tools (diff, log,
  search, `detached_read`) come in addition, never instead.
- A trusted subject runs its participants with the full shell, as the chat does, with no sandbox.
  Isolation applies only to an untrusted subject: no write, no egress from tools, no cross-read.
- On Windows an untrusted subject's Claude ran inside WSL2 in Detached's own distro, with interop
  and automount off, for the Linux sandbox; without WSL, an offer to install it or a consent to run
  unisolated.
- Why: reviewers need a real shell, and isolation costs only where a subject is hostile.

Rejected: moving Claude roles to Codex on Windows (Codex does not stop cross-reads); unisolated
runs as the default; no Council on Windows; host tools in place of the shell.
