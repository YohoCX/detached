# An agent told to finish finishes

2026-12-26, after the owner's bug: on another machine a mission could not be finished from its chat.

- `finish_session` ends the mission at once, on the machine where the agent runs: its work stops, its worktrees go, its
  branches stay, and History keeps the goal, the result, the checks and what is left.
- `finish` is the same act. It no longer opens the form of `Finish` and waits for a click.
- What would be lost, such as changes that are not committed, still stops it with the reason, unless `force` is given,
  and that asks the owner.
- The form is the person's own way, from the mission's menu.

Why: the form opened in the window of the machine where the agent runs. Nobody sat there, and the agent waited without
end. An agent told to finish has the person's word already
([an agent can do what a person can](2026-12-22-agents-do-what-people-do.md)).

Rejected: to show the form on the machine where the person is (a click for what was just asked in words).

Replaces the agent's proposal in [finish work](2026-12-09-finish-work.md).
