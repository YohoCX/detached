---
covers:
  - crates/core/src/run_record.rs
  - crates/kernel/src/session.rs
---
# core::run_record

## Purpose

Stores local measurements from agent turns and plan steps. Council uses the same turn record in
its existing event log.

## Public API

- `Metrics` holds the model, input and output tokens, wall duration in milliseconds and observed
  plan limit shares. `Metrics::total_tokens()` sums the reported counts for budgets.
- `LimitShare::between(before, after)` measures percentage-point changes in matching quota windows.
- `TurnRecord` identifies the turn, session and provider and stores its metrics, outcome, cost,
  effort setting and the brief's scope when the turn runs a scoped worker.
- `TurnOutcome` captures the provider's stop reason, failure or interruption.
- `StepRecord` stores step metrics and the optional `GateResult`. Its `PlanStep` holds the stage
  branch, base SHA, worker, attempt count, typed report, failure and gate log id.
- `Store::open(core, cwd)` locates the records. With a checkout it uses
  `<git common dir>/detached/runs/`. Otherwise it uses `runs/` in the app's data directory.
- `Store::save_turn` and `Store::save_step` atomically write one entry by id. Saving the same id
  replaces that entry. Ids use ASCII letters, digits and hyphens.
- `Store::turns()` and `Store::steps()` read entries in completion order, using ids to break ties.
- `Store::save_plan`, `active_plans` and `finish_plan` manage the runner's checkpoint under
  `<git common dir>/detached/loop/<plan id>/active.json`.
- `Store::write_plan_state(id, plan, start)` generates text from the approved plan and saved
  step records. It atomically replaces `<git common dir>/detached/loop/<plan id>/STATE` and
  returns the same text for the worker brief.
- `Store::estimate(scope, provider, model, effort)` returns the number of comparable worker
  turns and median measurements once enough samples exist.
- Kernel `Session::turn_metrics()` reads the active turn. The session's `last_run()` and the
  feed's `Item::End.record` expose the completed records for the shell.

## Flow

1. `kernel::session` starts measuring when it sends the prompt. It saves a turn on completion
   or interruption, with the token count and model available from the backend at the time.
   The turn starts with its account's saved quota baseline and uses a new pre-turn reading
   when available. A post-turn reading also updates the shared quota store.
2. Claude supplies a model from its turn initialization and assistant messages. An adapter that
   reports a model setting supplies the active id it confirmed when the prompt went out.
3. Chats save to `turns/` in the local store. Council appends `turn_finished` to its run log.
   A chat's save runs on the core pool, and its error notice follows the app lifetime.
   The `run_ended` event holds the Council's gate decision.
4. Mission cards and the room show measured models and durations from the session records.
   Mission Peek also shows reported tokens and limit shares and the latest recorded Council gate.
5. The plan runner saves each attempt to `steps/`. A retry replaces that step's entry and adds
   its measured tokens, duration and observed limit shares to the preceding attempts' totals.
   The startup checkpoint is written before dispatch and before publishing the attempt result.
6. Worker estimates read completed briefs from the same repository's turn store. The scope
   counts, context fit, provider, actual model and effort must match. Five comparable turns
   unlock the median duration. Each quota window needs five observed shares for its own median.

## Gotchas

- A quota share is the change in the account's utilization across a turn, so it can include
  other activity on the same account. It requires two samples with the same reset time and
  nondecreasing utilization. Missing samples and resets leave the share unknown.
- Tokens, model and cost can be absent if the provider supplied no value. An interrupted turn
  can still have a model and duration.
- Old records without a scope still load. Only successful scoped worker turns contribute
  estimates. A missing quota measurement contributes no sample. Measured zero counts.
- Old step records without plan details still load. Limit shares accumulate within each quota
  window and reset time. The step model is the most recently reported actual model.
- Each plan has its own STATE. Its verified HEAD starts at the approved SHA and advances
  through reports with passing gates. STATE uses each step's latest record, including its
  cumulative observed limit shares. When the plan has a token budget, STATE shows its original
  budget and total reported tokens spent across steps and retries.

## Tests

- `crates/core/src/run_record.rs` covers limit window matching and round-tripping records across
  linked worktrees, including an updated step gate result. It also covers estimate eligibility,
  the five-run threshold, missing or duplicate quota observations, and STATE before and after
  a failed check is retried. It also checks that an active checkpoint is shared across linked
  worktrees and can be removed while keeping STATE.
- `crates/kernel/src/session/tests.rs` covers saved records from both backend paths and the
  measurements retained on failure and interruption. It checks that the feed and disk contain
  the same records.
- `crates/app/tests/session_room.rs` checks the actual model and token count shown by the room and Mission Peek.
