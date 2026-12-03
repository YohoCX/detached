---
checked: 2026-12-02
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
  has an `item`, a `check` and optional repo-relative `paths` for module doc lookup. An optional
  positive `budget` counts reported input and output tokens for the whole plan.
- `report_step` takes the full commit `sha` and a `summary`. Each worker attempt can submit one.
- `resume_loop` takes the returned `plan` id and an optional retry `hint`. Patience and budget
  pauses and trust checkpoints require approval in the conductor chat; in its Auto or Full mode
  patience and budget pauses are allowed at once, trust checkpoints still wait for the user.
  Reports go to its inbox. Any chat of a named session can launch and resume a plan.
- `plans(scope, cx)` reads active steps on the local kernel or the subscribed host. Each
  `StepView` carries the workset, conductor, step, total and current state.

## Flow

1. Verify the checkout is a clean, trusted worktree in the mission, its agent settings are trusted
   and its defined check allows agent starts. Capture the trust fingerprint and protected refs.
   Show the plan, checkout, stage branch and starting SHA for confirmation, then publish initial STATE.
   The launch returns its id after saving the approved plan in `active.json`. A failed save
   returns an error and releases the checkout. The run then adds one session task per step (`by: loop:<plan id>`) before its first
   step and saves their ids in its progress. Recovery reuses tasks marked with that plan id.
   A passing step ticks its own task by id, so replaying the step ticks nothing new (`crates/kernel/src/workset/tasks.rs`). A failed task write
   is a notice, never a stop.
2. Wait for busy chats on the same provider before dispatching a step or retry, except the
   conductor and chats waiting for the owner's answer. Open a
   fresh worker conversation for each step in orchestrator mode, with the conductor's provider
   and model choices. Its host actions are `proc` on the stage checkout and `report_step`.
   Save the worker in the conductor's group; only the loop's first worker turns the conductor's
   wake on, so the owner turning it off sticks. Give it the item, check, current STATE summary,
   branch, SHA, previous verified report and matching `Docs::may_need` references. Save the
   dispatch and its starting HEAD before sending the brief.
3. Wait for the worker to end its turn and for its process to exit. Require a typed report that
   names the clean stage HEAD and a commit descended from the step's starting point.
4. Verify the trust fingerprint and protected refs before and after the defined check. Verify
   stage HEAD again, then save the result, usage across attempts, report and check log id to the
   repository's run-record store. Regenerate STATE before advancing or reporting a failure.
5. On a failure, send the reason and any check log query to the conductor. A rate limit with
   a future reset schedules a retry for that time. If the failure gives no reset, use the latest
   future reset among the worker account's exhausted windows in the quota store. A failure
   without a known reset pauses for resume. A retry reopens the same worker with the last reason,
   STATE and any guidance.
6. After two consecutive repeats of the same stage snapshot or gate failing set, pause for
   approval and clear the streak on approved resume. Five unsuccessful attempts end the plan.
   Usage-limit failures are exempt.
   A spent budget also pauses for approval before another dispatch, even after a passing step.
7. On startup, reopen active checkpoints in the workspace repositories. Restore saved pauses
   and reset waits. For an interrupted dispatch, a clean descendant of the dispatched HEAD goes
   through the gate using the saved report or the commit subject. A completed gate result for
   that dispatch is reused. If the worktree is dirty, save the index and working tree to backup
   refs, restore the worktree to its current HEAD and rerun the step in a fresh conversation.
   A clean checkout at the dispatched HEAD with no report also reruns the step.
8. Remote clients send prompts and approvals through the host chat and use its Stop action.
   The host publishes active step state to the room. On reconnect the client takes a fresh
   snapshot, including reports saved while its link was down.

## Gotchas

- The launch requires a one-time confirmation, allowed at once in the chat's Auto or Full mode.
  The Council launch setting can refuse it.
- One plan loop owns the checkout until it completes or stops. The worker commits its changes.
- The worker, its defined processes and the plan's check start with Git transports disabled
  through `GIT_ALLOW_PROTOCOL`. Orchestrator mode gives the worker a full shell.
- The runner compares local branches to the approved baseline. A branch that existed then and
  is checked out in no worktree pauses the plan if it moves or goes. The stage branch, branches
  checked out elsewhere, new branches, tags, remote-tracking refs and the stash may change.
  The owner's confirmation takes the current branches as the new baseline.
- A trust change ends the active worker and saves a checkpoint. Resuming rechecks checkout
  trust and agent settings before accepting the current fingerprint. A saved plan from before
  trust baselines were recorded also requires confirmation before continuing.
- The stage snapshot hashes the same checkout contents used for turn restore. The hash ignores
  commit metadata and includes working changes. Each step tracks its own streak.
- Budget checks use completed-turn records, so a turn can exceed the threshold before the plan
  pauses. Approval at the budget pause authorizes the remaining work in the approved plan.
- Group Stop cancels a worker, gate, pause or timer. Once a worker turn is underway, chat turns
  take priority at the next dispatch.
- `active.json` beside STATE holds the approved plan, current dispatch or result, and retry
  state. Stop and completion remove it. A checkout or trust refusal pauses recovery until
  `resume_loop` can recheck it.
- Recovery reuses the saved step record ID and the attempt's inbox report ID. If the inbox
  save fails, the settled checkpoint remains available for recovery.
- Backup refs end in `/tree` and `/index` under `refs/detached/loop/`. Ignored files stay
  in place unless already tracked or staged. Backup and cleanup leave the stage branch at its
  current commit. A check interrupted before it records a result can run again.
- STATE lives at `<git common dir>/detached/loop/<plan id>/STATE` and stays out of the checkout.
  If publication fails, the loop stops and any saved attempt stays in the run-record store.

## Tests

- `crates/core/src/sessions/plan_loop.rs` covers brief content, checkout and report validation,
  rejecting a check that changes the worktree, detecting changed trust and protected branches,
  blocking a Git push from a plan check, and classifying interrupted dispatches.
- `crates/core/src/git/snapshot.rs` checks that both staged and working contents are backed up
  before cleanup and ignored files are kept.
- `crates/kernel/src/session/tests.rs` covers a failed gate, the resumed conversation, a fresh
  worker for the next step, saved reports and metrics, and STATE on disk and in the brief after
  approval. It also covers budget approval, patience, the hard stop, reset timing, and chat
  priority before retry but not to a chat waiting for the owner, checkpointing a running step on trust revocation, and a confirmed
  resume accepting a deleted branch.
- The session tests also check a worker that sleeps to a saved reset without receiving one from
  its own connection.
- `crates/kernel/src/session/plan_loop.rs` replays saved dispatches and checks that a landed
  commit reuses its gate result and a dirty checkout starts the step again with a backup.
  `auto_mode_resumes_a_budget_pause_and_a_trust_checkpoint_still_waits` checks the two pauses
  in Auto mode. Its loopback test finishes a worker during a drop, restarts from a saved pause and checks
  that the gate ran once and the record and inbox each contain one result.
- `crates/app/tests/chat.rs` covers the budget on the launch and continuation cards, the reason
  for a trust checkpoint and declining either action.
