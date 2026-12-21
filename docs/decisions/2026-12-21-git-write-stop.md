# A cancelled git write is never force-killed

2026-12-20, revised 2026-12-21 in the review.

- A cancelled or timed-out git write gets a polite stop (SIGTERM) on Unix, which lets git remove its
  lock files, and is then left to finish while the op reports stopping; the repo lock is released
  when git exits.
- Windows cannot ask a windowless console process to stop, so a write there is left to finish.
  `taskkill /F` is kept for reads and non-git processes only.
- Worktree removal finds git repositories nested at any depth in ignored directories and never
  deletes one; a save keeps a hardlink on Windows as on Unix.

Why: a git killed mid-write leaves `index.lock` behind and the repo locked for every later command.

Rejected: `taskkill` without `/F`, which never stops a console process, and `taskkill /F` mid-write, as before.
