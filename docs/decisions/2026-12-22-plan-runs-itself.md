# A mission's plan runs itself

Decided 2026-12-22 by the owner; the details are in [the plan](../plans/0.11.0.md), block L.

- A mission has one list of tasks that name what they come after. Detached itself starts a worker for every task that is
  ready, side by side or in order, checks the result, puts it into the mission's branch and starts what follows. The plan
  loop, workers started by hand and the checklist become this one thing.
- The lead writes and changes the list, answers workers, takes apart what is stuck and talks with the person. A finished
  task does not wake it. With the list done it goes on to the next work by itself; a task that needs the owner's decision
  waits alone.
- The list changes on the move, by the lead and by the owner. No approval of a plan or of an assignment.
- There is one kind of mission. A repository's setting says where the work goes: a merge request or the local `main`.
- Goal, decisions and tasks live outside the chat, so the lead can start a fresh conversation under the same chat, and a
  new version of the CLI is taken without losing it. Long commands belong to Detached, not to the CLI.

Why: in long work the owner asked again and again what is going on, what was decided and whether the plan is ready, and
the lead's context filled up with starting and watching workers.

Rejected: a second kind of mission for long work (a short one is the same list with one task); a lead that dispatches
every worker; waiting for the owner after each task.

Replaces in [missions](2026-11-27-missions.md) the approval of the plan and, among the rejected, "parallel steps inside a
plan" and "the runner committing": a step had no worktree of its own then, and there was no check of the joint result.
Replaces the [checklist per mission](2026-12-03-mission-tracker.md).
