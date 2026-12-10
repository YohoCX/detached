---
checked: 2026-12-07
covers:
  - crates/kernel/src/session/plan_loop.rs
  - crates/core/src/sessions/plan_loop.rs
---
# Plan loop runner

## Purpose

Run a mission's ordered plan in one stage worktree, one fresh worker per step, gated by the
checkout's defined check and recorded in the repository's run-record store.

## Public API

- `loop` host action: the stage worktree's absolute `repo`, its `branch`, ordered `steps` (`item`,
  `check`, optional repo-relative `paths` for doc lookup) and an optional positive token `budget`.
- `report_step` takes the full commit `sha` and a `summary`; one per worker attempt.
- `resume_loop` takes the `plan` id and an optional retry `hint`; only the conductor chat can resume.
  With a full-SHA `commit` the failed step counts as reported with it (the `hint` is the summary):
  `Run::resumed` runs `verify`, and a pass goes on to the next step while a failure pauses again
  and reports why.
- `stop_loop` takes the `plan` id and stops a plan of the caller's named session (any chat of it)
  as the owner's Stop does, then waits until the plan is gone and its checkout free. Another
  session's plan is refused by name. It does not need an app-started turn.
- `plans(scope, cx)` lists `StepView`s (workset, conductor, step, total, `StepState`) from the
  local kernel or the subscribed host.

## Flow

1. Launch runs from an active turn of a session chat. `Plan::prepare` and `Plan::guard` check a
   clean, trusted stage worktree in the mission, trusted agent settings and a check process that
   lets agents start it, and capture the trust fingerprint and protected refs (`Guard`).
2. The owner confirms the plan, checkout, branch and starting SHA. The id is returned only after
   `active.json` is saved; a failed save releases the checkout.
3. Before the first step the run adds one session task per step (`tasks::plan_started`) and keeps
   their ids in its progress; a passing step ticks its own task, so a replay ticks nothing new.
4. Before each dispatch it waits for busy chats on the same provider, except the conductor and
   chats waiting for the owner.
5. Each step opens a fresh worker in orchestrator (Full) mode with the plan's `agent` choices,
   the rest from the conductor as for `work`, fixed at the plan's start; joins it to the conductor's group (only the first worker turns wake on) and saves
   the dispatch and its HEAD before sending the brief (`Plan::brief`).
6. The brief carries the item, check, HEAD, STATE, the previous verified report and
   `Docs::may_need` for the step's `paths`.
7. After the turn ends and the worker process exits, the attempt needs an end-turn stop and a
   `report_step` naming the clean stage HEAD, a descendant of the step's base.
8. `verify` rechecks the guard and the report around `gate::run_once_on`, then saves the
   `StepRecord` and regenerates STATE before advancing or reporting a failure.
9. A failure goes to the conductor's inbox with any gate log query. A rate limit with a future
   reset sleeps until then; without one the quota store's latest exhausted window is used; with
   no known reset the plan pauses for resume.
10. A retry reopens the same worker with the reason, STATE and hint; the next step gets a fresh one.
11. The same stage snapshot or failing set unchanged twice pauses for approval (patience). Five
    attempts end the plan, not counting usage-limit failures. A spent budget pauses before the next
    dispatch, even after a pass.
12. On startup `recover` reopens `active.json` in every workspace repository, restores pauses
    and reset waits, and replays an interrupted dispatch through `Plan::recover`.
13. Recovery verifies a clean descendant of the dispatched HEAD with the saved report or the
    commit subject. A dirty tree is backed up and cleaned, and a clean HEAD with no report reruns
    the step in a fresh conversation.

## Gotchas

- Launch and patience/budget resumes go through `ask_action`, allowed at once in Auto or Full
  mode; trust checkpoints use `ask_user` and always wait. `CouncilStart::Never` refuses workers.
- One plan loop owns the checkout until it stops or completes; `busy` also blocks during startup
  recovery, and `holder` words the refusal with the plan, its state and `resume_loop` or
  `stop_loop`. The worker commits its own changes.
- A step's brief and retry prompt tell the worker to run commands in the foreground: ending the
  turn ends the step and kills a background command.
- Worker, its processes and the check run with Git transports off through `GIT_ALLOW_PROTOCOL`;
  orchestrator mode still gives the worker a full shell.
- `Guard` compares local branches checked out in no worktree to the baseline; one that moves or
  goes pauses the plan. The stage branch, checked-out branches, new branches, tags, remote refs
  and the stash may change. Confirming takes the current branches as the new baseline.
- A trust change that moves the settings' key ends the worker and checkpoints; moved bytes with the same
  key do not (`Guard` holds the trusted fingerprint and the key); resuming rechecks trust before accepting the
  current fingerprint. A saved plan without a baseline also needs confirmation.
- Budget counts completed turns, so a turn can overshoot before the pause. Approving the budget
  pause authorizes the rest of the plan.
- Group Stop cancels a worker, gate, pause or timer. Chats take priority again at each dispatch.
- Stop and completion remove `active.json`. A checkout or trust refusal during recovery pauses
  until `resume_loop` can recheck it.
- Recovery reuses the step record id and the attempt's report id (`report:<plan>-<step>-<attempt>`),
  so the record and inbox hold one result each.
- Backups go to `refs/detached/loop/<dispatch id>/tree` and `/index`; ignored files stay unless
  tracked or staged, and the stage branch is not moved.
- STATE is `<git common dir>/detached/loop/<plan id>/STATE`, outside the checkout. A failed
  publish stops the loop; saved attempts stay in the run-record store.

## Tests

- `crates/core/src/sessions/plan_loop.rs`: `the_gate_and_report_are_bound_to_a_clean_stage_commit`,
  `a_plan_gate_cannot_push`, `the_brief_includes_stage_state_previous_report_and_covered_docs`.
- `crates/core/src/git/snapshot.rs`: `recovery_backs_up_staged_and_working_contents_before_cleaning`.
- `crates/kernel/src/session/tests.rs`: `a_plan_*` cases for a failed launch save, in-place retry
  then a fresh worker, trust revocation, a moved branch, patience and the hard stop, quota resets
  and chat priority.
- `crates/kernel/src/session/plan_loop.rs`: `auto_mode_resumes_a_budget_pause_and_a_trust_checkpoint_still_waits`,
  `a_dropped_loop_reports_and_recovers_once_on_a_new_host`, `recovery_reuses_a_landed_steps_completed_gate`,
  `recovery_backs_up_dirty_edits_and_dispatches_the_step_again`,
  `stop_loop_ends_its_own_session_s_plan_outside_a_turn_and_refuses_another_s`.
- `crates/kernel/src/session/tests.rs`: `resume_with_a_commit_accepts_a_step_that_is_already_done`,
  `stop_loop_frees_the_checkout_of_a_paused_plan`.
- `crates/app/tests/chat.rs`: `a_plan_loop_shows_its_stage_branch_steps_and_budget_before_launch`,
  `a_plan_loop_shows_why_trust_needs_a_new_confirmation`.
- Run: `make check`, or `cargo test -p detached-kernel plan`.
