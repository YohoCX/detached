# An untrusted subject gets a read-only review, and no Fix

2026-11-12, the owner. It replaces the sandboxed clone of
[orchestrator mode](2026-11-12-orchestrator-mode.md) for untrusted subjects.

- Participants read and report findings in the pinned export, under the verified isolation: the
  sandboxed shell plus `Read`, `Grep`, `Glob` and the host tools; `denyWrite` on the tree;
  `denyRead` on the secret classes, peers' trees and the records; network deny with
  `strictAllowlist`; a temp dir per session.
- Nothing writes and nothing commits. There is no Fix: the card offers "mark the repo trusted" or
  "fix it yourself". Trusted subjects keep orchestrator mode.
- Why: a free, committing agent on untrusted code inside Claude's sandbox did not hold: the
  sandbox's mandatory denies on `.git/hooks` and `.git/config`, toolchains under a denied `$HOME`,
  the CLI's login in its config dir, no git identity, deny-wins `Read` rules, no sandbox for the
  host's `git bundle`, a clone lacking MR commits and filling the disk.

Rejected: the sandboxed clone with an in-sandbox bundle.
