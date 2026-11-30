---
covers:
  - crates/kernel/src/session/plan_loop.rs
  - crates/core/src/sessions/plan_loop.rs
---
# Plan loop runner

## Purpose

Run a mission's ordered plan in one stage worktree. Reuse the mission worker, the checkout's
defined check and the run-record store.

## Public API

- `loop` takes the stage worktree's absolute `repo`, its `branch` and ordered `steps`. Each step
  has an `item`, a `check` and optional repo-relative `paths` for module doc lookup.
- `report_step` takes the full commit `sha` and a `summary`. Each worker attempt can submit one.
- `resume_loop` takes the returned `plan` id and an optional `hint`. The conductor uses it to
  retry a paused step. Progress and failures are delivered to its inbox.

## Flow

1. Verify the checkout is a clean, trusted worktree in the mission and that its defined check
   allows agent starts. Show the plan, checkout, stage branch and starting SHA for confirmation,
   then publish the initial STATE.
2. Open a fresh worker conversation for each step, with the conductor's provider and model
   choices. Save the worker in the conductor's group. Give it the item, check, current STATE
   summary, branch, SHA, previous verified report and matching `Docs::may_need` references.
3. Wait for the worker to end its turn and for its process to exit. Require a typed report that
   names the clean stage HEAD and a commit descended from the step's starting point.
4. Run the defined check on that commit and verify the stage HEAD again. Save the result, usage
   across attempts, report and check log id to the repository's run-record store. Regenerate STATE
   from the saved records before advancing or reporting a failure.
5. On a failure, send the reason and any check log query to the conductor. Resume reopens the same
   worker conversation with that reason, STATE and optional guidance. Group Stop also cancels a
   running check or releases a paused loop.

## Gotchas

- The launch always requires a one-time confirmation. The Council launch setting can refuse it.
- One plan loop owns the checkout until it completes or stops. The worker commits its changes.
- The active loop and its pause live in the host process. Completed attempt records live in the
  git-dir store.
- STATE lives at `<git common dir>/detached/loop/<plan id>/STATE` and stays out of the checkout.
  If publication fails, the loop stops and any saved attempt stays in the run-record store.

## Tests

- `crates/core/src/sessions/plan_loop.rs` covers brief content, checkout and report validation,
  and rejecting a check that changes the worktree.
- `crates/kernel/src/session/tests.rs` covers a failed gate, the resumed conversation, a fresh
  worker for the next step, saved reports and metrics, and STATE on disk and in the brief after
  approval.
- `crates/app/tests/chat.rs` covers the confirmation card and declining the launch.
