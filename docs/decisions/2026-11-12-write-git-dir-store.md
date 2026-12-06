# Write: files and refs under the git directory

2026-11-12, accepted by the owner on 2026-11-16.

- Files under `<git common dir>/detached/`: run records and local assets.
- Refs under `refs/detached/`: chat turn snapshots in `turns/`, plan-loop recovery backups in
  `loop/`, and in `subjects/<run>` the head of someone else's MR, fetched with
  `git fetch <remote> <MR head ref>` for a Council run and removed with the run.
- Transient files in a checkout's git dir: a snapshot's private index `detached-<pid>-<nanos>.index`,
  removed after use (a crash can leave one).
- In a managed worktree's own git dir: the `detached-registration` marker, and `detached-copy-*`
  staging files while its recipe copies are published (a failed copy can leave one).
- Nothing else in the repo changes.
- Why: per-repo data follows every linked worktree, stays out of the working tree and is never
  pushed or cloned; a Council over an MR needs its commits without a checkout.

Rejected: a `.revmux/`-style folder in the working tree; checking the MR's branch out in the
owner's worktree.
