# Council graphs

2026-11-13, the owner chose all three graphs for imported revmux rounds.

- Flow: agents → raw findings → merged findings → verdicts, with findings dropped at synthesis or
  rejected at verification.
- Timeline: each participant's activity on a shared clock, quiet gaps, findings and stage
  boundaries.
- The task tab: a vertical history of the task's rounds, with severity counts, the fix commits
  between rounds, and each round's findings labeled with their fate later (fixed, returned or
  still open).
- The round tab switches between Flow, Timeline and Findings. Findings keeps the review, its
  Markdown body, suggested fix and the diff of the round's reviewed range together; with no range,
  HEAD → worktree.
- An imported round has no pinned heads, so its threads come from file and title overlap,
  source membership and nearby lines: an estimate, where a missing finding reads as "fixed".

Rejected: a single text view, which hides merging, gaps in activity and changes between rounds.
