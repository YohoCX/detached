# Write: merging or discarding a Fix's or a finder's branch

2026-11-12, accepted by the owner on 2026-11-16.

- Merge fast-forwards the subject's branch to a Fix branch or a kept finder branch
  (`detached-run/<run>/<participant>`), on the owner's button only, with
  `-c core.hooksPath=<empty dir>` so no hook the agent wrote runs as the owner. Changed hook files
  show as their own diff first.
- Merge exists only when the subject is a local branch, and is refused when that branch's worktree
  is dirty or the merge is not a fast-forward (with several finders, usually the second one; the
  owner merges it with git). Nothing is pushed.
- For a remote branch or an MR the branch is kept for the owner to push.
- Discard deletes a finder's branch and its worktree after a confirm.
- Why: the owner takes an agent's work, or drops it, without leaving the client, and his tree is
  never left mid-merge.

Rejected: merge commits and conflict resolution in the client; an automatic merge.
