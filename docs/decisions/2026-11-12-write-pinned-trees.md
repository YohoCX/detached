# Write: a tree of its own for each Council participant

2026-11-12, accepted by the owner on 2026-11-16.

- Every run makes a pinned tree at the subject's SHA with hooks off
  (`-c core.hooksPath=<empty dir>`), removed at the run's end:
  - trusted subject: a `git worktree add --detach` at `data/trees/trusted/<run>/pinned/`, where
    verifiers read;
  - untrusted subject: not a worktree but an export from raw git objects (no filters, archive
    attributes, hooks or global config) to `<untrusted root>/<run>/pinned/`, per user, 0700,
    outside the config, data and cache tiers so the repo's git dir never names it. One lock across
    instances covers export through shutdown; leftovers are removed under it.
- A trusted subject's finders each get a worktree of a branch `detached-run/<run>/<participant>`
  at that SHA, under `data/trees/trusted/<run>/finders/`. At the run's end: no commits and no
  changes remove both; commits and a clean tree keep the branch only; uncommitted changes keep
  both, marked in the run view. Merge and Discard of a kept branch:
  [2026-11-12-write-fix-merge.md](2026-11-12-write-fix-merge.md).
- Why: participants work from a fixed point and the owner's tree is never touched; in orchestrator
  mode their commits are the work the owner reviews.

Rejected: running participants in the owner's worktree; a shared detached tree that keeps no
commits.
