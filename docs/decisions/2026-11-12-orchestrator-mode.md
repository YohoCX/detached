# Orchestrator mode, and trust by workspace or repo

2026-11-12, the owner.

- On a trusted subject, agents and Council finders get the full shell, file tools and commits, with
  no permission prompts and no sandbox. Each works in its own worktree on its own branch; verifiers
  read in the pinned tree. Detached shows their commits and the owner merges what he wants. Fix is
  the same flow.
- An untrusted subject gets a read-only review and no Fix
  ([2026-11-12-untrusted-read-only.md](2026-11-12-untrusted-read-only.md)).
- The owner can mark a whole workspace or repo trusted. Trusted in it: local branches with no
  upstream or one on a `refs/heads/*` branch of the repo's own remote, colleagues' branches of that
  remote, and its MRs. Untrusted: a branch whose upstream is `refs/pull/*`,
  `refs/merge-requests/*`, another remote or a URL, a best-effort guard against the common fork
  checkouts. Code the owner brings in any other way is his, as with `claude` in a terminal.
- MRs from a fork stay untrusted unless "include forks" is ticked for that repo or workspace. Repos
  not trusted as a whole keep the per-branch mark.
- Marks show on the Sharing page and in Council's start form, are stored per machine in the
  personal scope and never shared through git.

Rejected: trust only per branch.
