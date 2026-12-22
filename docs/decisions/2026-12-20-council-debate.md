# Council's debate across up to three models

2026-12-20, taken by default until the owner says otherwise.

- The `dialectic` mode seats up to three different providers (Claude, Codex, Antigravity, whichever
  are enabled and have a CLI), not two runs of one model.
- Each side drafts blind, then up to `MAX_REBUT_ROUNDS` (2) rebuttal rounds that stop early when no
  new objection appears or all agree. A side changes position only by citing the argument or
  evidence (a test, a command's output) that changed it.
- Scouts: a participant can ask a cheap read-only model a question; the answer (at most 400 tokens,
  facts with `file:line`) lands on a facts board every participant sees, and is not asked again.
- A model writes the summary: who changed their mind and why, and the disagreements left open for
  the owner. Stats compare a debate's findings with a single self-checking run.
- Council starts from an MR page and from a markdown file, reusing Council's own form.

Why: two runs of one model agree on the same blind spots; different providers disagree usefully.

Rejected: two Claude Opus seats, the previous default.
