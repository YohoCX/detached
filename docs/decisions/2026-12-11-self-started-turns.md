# A turn the agent starts itself is a turn

Decision for 0.8.9, recorded 2026-12-11.

Claude Code starts a turn of its own when a background task or monitor finishes: 163 of 800
turns in the owner's transcripts. The kernel had `State::Idle` and no `ActiveTurn` in such a
turn, so `work`, `loop`, `resume_loop`, `mission`, `assemble`, Council launch, `define` and `gate`
refused with "from an active turn", and the agent told the owner to write "continue".

1. The Claude client sends `Update::TurnBegan` on the first stream event or assistant message while no turn
   runs (the real CLI sends `task_notification`, `init`, `status`, then `message_start`), and marks itself busy as a prompt does. The kernel, `Idle`
   and not a worker, goes `Running` with an `ActiveTurn`; `turn_at`/`same_turn` then work for
   every action. The usual `Ended` closes it: `Item::End`, metrics, trust re-check, `next_turn`.
2. Stop, the queue and steering, a held wake, hibernation and the session list follow from the
   state alone; nothing else was changed.
3. The turn takes no start snapshots (they are taken before the prompt goes out, off the UI
   thread, and a turn that has begun cannot wait for them), so it lists no changes. Its edits
   show in the next prompted turn's diff.
4. Codex and ACP turns are always app-started; they send no signal.
5. A turn the CLI begins after a result whose `Ended` has not gone out yet (the end waits for the
   context usage and the limits) is announced right after that `Ended`, so the kernel is `Idle`
   when `TurnBegan` arrives and does not drop it.

Rejected: reading the CLI's task notification as the start (the turn's first output is the one
frame every turn has, and a notification can arrive with no turn after it); taking the snapshots
late (the turn's start tree would be wrong); letting workers begin turns this way (their plan
step ends on `Idle` and would end on a notification turn).
