---
checked: 2026-12-25
covers:
  - crates/kernel/src/session/plan.rs
  - crates/kernel/src/session/plan
  - crates/kernel/src/session/fresh.rs
  - crates/core/src/sessions/tasks.rs
  - crates/core/src/sessions/tasks
---
# kernel::session::plan

## Purpose
Runs a mission's list of tasks: a worker for each ready task, in a worktree of its own, its finished
work joined and checked, the lead woken for what needs it
([decision](../../../../decisions/2026-12-22-plan-runs-itself.md)). The list itself, its rules and its git
are in `core::sessions::tasks`; the screens use `kernel::workset::tasks`.

## Public API
- Screens: `workset::tasks::get(scope)` (`Tasks`, a `List` by session), `progress`, `edit(scope, session, Edit)`.
  `Edit::add`, `set_state`, `start_now`, `place`, `tell`, `drop_task`, `pause`. Changes come as `On::Tasks`.
- Core: `tasks::list`, `edit` (the owner's, told to the lead later), `edit_as_lead`, `claim`, `short`,
  `idle_news`, `take_news`, `Goes` (block `workGoes`), `memory::read`, `tree::{open, deliver, remove}`.
- Kernel: `look` (start what can start), `recover` (at launch), `halt` (the owner's Stop), `stop_mission`,
  `at_work`, `any`, `titles`.

## Flow
0. `recover` first ends what 0.11.2 ran as a plan of its own (`tasks::stop_old_plans`): its next step is `Stuck` in
   the list, its lead gets a message, and its commits stay on the branch. A list that cannot be written
   keeps the old plan for the next start.
1. The lead's `track` or the owner's edit is written under the list's lock; `look` runs one `pass` per mission.
2. `claim` moves ready tasks to `Now` in the list's order. A held one says why in `why`; memory, limits
   and the owner's uncommitted edits are looked at again every 20 s. It takes a place of `session::room`,
   gives it back before it says that it waits for the lead or for a limit, and then every mission
   with a task that waits is looked at at once (`freed`).
3. `run.rs` opens the worktree, runs the worker (`worker.rs`, in Full, tools `proc`, `report_step`, `ask_lead`)
   and gives its report to `tree::deliver`: merge the mission's branch in, check, move the branch.
   The task keeps its brief, notes and old worker until the new one shows that it has heard them; one stopped before
   that is replaced by a new conversation with all of it. A note given to a running worker leaves the list
   after the turn, and only when the agent has it; else it goes in the next prompt.
4. A conflict or a failed check is the worker's next prompt. After five attempts the task is `Stuck`.
   A limit is waited out on the wall clock (`clock::until`) once, over a restart too: only the reset, a note,
   another agent or a stop ends the wait. A worker that changed the repository's agent settings leaves its
   task `Stuck`.
5. Questions, stuck tasks and an empty `Next` wake the lead through its inbox, which opens its closed chat;
   finished tasks and the owner's edits are added to its next prompt (`news`).
6. `fresh.rs`: with `freshStart` on, a lead whose context is 80 % full closes before its next turn, its chat
   opens a new conversation, which takes over the inbox and the list and gets `memory.md` and the last messages.
   The list keeps the lead's agent, model and effort as they are now: a task whose worker was of another agent
   begins with a new one.

## Gotchas
- A task without `paths` counts as touching its whole repository.
- `Start now` passes the memory, limit and step-by-step holds, never the setting that no worker may start.
- Work that no branch has is committed before its worktree goes, and the task's branch stays; the person
  and the lead are told once on which branch it is.
- Lists of 0.10 open as `Later` and `Done`; 0.10 hosts send bare arrays, which `calls::worksets` reads.

## Tests
- `crates/kernel/src/session/plan/tests.rs`: side by side and in order, a conflict, Stuck, an edit on the
  move, a restart in the middle, a limit, a fresh conversation. `crates/core/src/sessions/tasks/tests.rs`.
- Run: `cargo test -p detached-kernel --lib session::plan::`.
