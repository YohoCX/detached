# Merge radar: exact conflicts between agent branches

2026-12-20.

- The session's overlaps run `git merge-tree --write-tree` pairwise between its agent branches, in
  temporary objects; a dirty worktree is snapshotted first. They report real hunk conflicts
  (`file:line`) and a suggested merge order, and fall back to shared paths when merge-tree cannot run.

Why: "both touch this file" flagged most pairs; only real conflicts need the owner.

Rejected: "both touch this file" alone, as before.
