# Council calibration is removed until its redesign

2026-11-19, the owner.

- 0.6.1 dropped the Stats page's Calibration section with its corpus and runner. The Stats page
  keeps the suggestion and the disposition tables.
- A redesign would be passive, from the owner's Fix, Dismiss and Defer, plus an opt-in benchmark
  with a real estimate and a confirm.
- Why: one click started a 20-subject pass on a guessed 3 M tokens a subject, with no choice of
  subjects, no confirm and no measured budget.

Rejected: keeping the corpus code for the benchmark; it is in git history (v0.6.0), and a benchmark
would pick its subjects differently.
