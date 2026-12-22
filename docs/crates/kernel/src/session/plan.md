---
checked: 2026-12-23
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
1. The lead's `track` or the owner's edit is written under the list's lock; `look` runs one `pass` per mission.
2. `claim` moves ready tasks to `Now` in the list's order. A held one says why in `why`; memory, limits
   and the owner's uncommitted edits are looked at again every 20 s.
3. `run.rs` opens the worktree, runs the worker (`worker.rs`, in Full, tools `proc`, `report_step`, `ask_lead`)
   and gives its report to `tree::deliver`: merge the mission's branch in, check, move the branch.
4. A conflict or a failed check is the worker's next prompt. After five attempts the task is `Stuck`.
5. Questions, stuck tasks and an empty `Next` wake the lead through its inbox; finished tasks and the owner's
   edits are added to its next prompt (`news`).
6. `fresh.rs`: with `freshStart` on, a lead whose context is 80 % full closes before its next turn, its chat
   opens a new conversation, which takes over the inbox and the list and gets `memory.md` and the last messages.

## Gotchas
- A task without `paths` counts as touching its whole repository.
- `Start now` passes the memory, limit and step-by-step holds, never the setting that no worker may start.
- Work that no branch has is committed before its worktree goes, and the task's branch stays.
- Lists of 0.10 open as `Later` and `Done`; 0.10 hosts send bare arrays, which `calls::worksets` reads.

## Tests
- `crates/kernel/src/session/plan/tests.rs`: side by side and in order, a conflict, Stuck, an edit on the
  move, a restart in the middle, a limit, a fresh conversation. `crates/core/src/sessions/tasks/tests.rs`.
- Run: `cargo test -p detached-kernel --lib session::plan::`.
