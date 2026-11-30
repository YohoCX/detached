# Five ideas from shellio ship in 0.8.0

2026-12-01, the owner ("давай возьмём"; "сразу в 0.8.0 выпускаем"), after a read of shellio (dsbasko/shellio,
ADR-0043, roadmap P2.4, P2.8, P3.4, P1.6). Plan: [PLAN-0.8.0.md](../../PLAN-0.8.0.md), phase 7.

## Decided

- Limits, one approach for every provider: one shape in `core::backend`, filled by each backend from what its
  provider reports, kept per provider and account, shown by one widget in the left rail's quota strip and the
  composer as the design has it (amber at 10 % left), dimmed when older than 30 minutes.
- Keep awake while agents work: the host holds an idle-sleep inhibitor while any turn runs or waits, window or not
  (logind `Inhibit("idle")` on Linux, `PreventUserIdleSystemSleep` on macOS); Auto by default, On and Off in Settings.
- An AI commit message in acceptance, tied to HEAD and the tree OID; stale when either moves; never over typed text.
- Which-key and `f` labels on top of ⌘K: a hint of the next keys after a leader, and two-letter labels on every
  visible target.
- Agent resource metrics: CPU and memory of each agent's process tree, shown where the agent is.

## Rejected

- shellio's status-line chips with 80 % and 90 % tones: the design's quota strip already holds limits.

- Leaving them for 0.8.x: each is small and self-contained.
