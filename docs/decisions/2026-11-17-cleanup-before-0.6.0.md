# Claude's old paths and the closed plans go before 0.6.0

2026-11-17, the owner.

- Claude's ACP adapter path and the chat's bun sidecar went without waiting for
  `make agent-login`; Claude runs on the
  [direct connection](2026-11-16-claude-direct-connection.md) alone. All Claude-on-ACP code went;
  the fake-ACP tests run on a Codex-shaped manifest.
- The spike and its CI workflow went; its fixtures live in `crates/core/tests/fixtures/claude`.
- Closed plans are deleted, not archived; git keeps them.
- The `LEGACY` settings migration went: only 0.1 and 0.2 wrote the top-level `folders` and
  `excludedRepos`.
- Why: the direct connection replaced both Claude paths; what was left cost builds, CI jobs and a
  bun toolchain, and old plans sent readers to rules the code no longer follows.
- The way back, if the direct connection fails on the owner's login: a `git revert` of the removal
  commits.

Rejected: keeping a Claude ACP manifest for the fake-ACP tests; waiting for the spike rerun and
`make agent-login`; archiving the plans.
