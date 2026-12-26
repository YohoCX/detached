# A mission's plan runs itself

Decided 2026-12-22 by the owner; built in 0.11.0.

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

How it is built:

- The list is `tasks.json` beside the session's manifest, with `memory.md` written from it on each change
  (`core::sessions::tasks`). `kernel::session::plan` runs it; lists of 0.10 open as Later and Done, so none starts by itself.
- A task has the branch `detached-task/<session>/<id>` and a worktree under the data folder. A repository takes one finished
  task at a time: the mission's branch is merged into the task's, the check runs there, and only a result that passed moves
  the mission's branch. A failure goes back to the worker, five attempts at most.
- Tasks whose `paths` do not meet run side by side; one without paths runs alone in its repository.
- With On its own the list starts by itself; step by step it waits for `Start now`. Stop on the lead or a worker pauses it.
- The mission's agent is no longer offered `work`, `loop` and `mission`. The plan loop and the approval of a brief are gone
  since 0.11.3: a conversation that still calls them is told of `track`, and a plan that ran at the update stops in the
  list. No launch asks for the mission's approval.
- A fresh conversation is a trial behind `"freshStart": true` in `settings.json`: at 80 % of the context the next turn opens a
  new conversation in the same chat, which gets the memory and the last six messages, the inbox and the lead of the list. It
  waits while a worker, a Council or a watch started by hand still reports to the old one.

Rejected: a second kind of mission for long work (a short one is the same list with one task); a lead that dispatches
every worker; waiting for the owner after each task.

Replaces in [missions](2026-11-27-missions.md) the approval of the plan and, among the rejected, "parallel steps inside a
plan" and "the runner committing": a step had no worktree of its own then, and there was no check of the joint result.
Replaces the [checklist per mission](2026-12-03-mission-tracker.md).
