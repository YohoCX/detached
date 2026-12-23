---
checked: 2026-12-07
covers:
  - crates/core/src/run_record.rs
  - crates/kernel/src/session.rs
---
# core::run_record

## Purpose
Local measurements of agent turns and plan steps (model, tokens, duration, quota share), the plan
runner's checkpoint and `STATE` file, and worker estimates drawn from past turns.

## Public API
- `Metrics` — model, `(input, output)` tokens, `duration_ms`, `limit_share`; `total_tokens()`
  for budgets, `add_turn` to accumulate attempts.
- `LimitShare::between(before, after)` — percentage-point change per quota window.
- `TurnRecord` — turn id, session, provider, metrics, `TurnOutcome`, cost, effort and the
  worker brief's `Scope`; `StepRecord` — step metrics, `GateResult` and `PlanStep`.
- `Store::open(core, cwd)` — `<git common dir>/detached/runs/` for a checkout, else `runs/` in
  the data directory (no plan store then).
- `save_turn`, `save_step` — atomic, one `run-<id>.json` per id, replaced on resave; `turns()`,
  `steps()` — in completion order, ties by id.
- `save_plan`, `active_plans`, `finish_plan` — `<git common dir>/detached/loop/<plan>/active.json`.
- `write_plan_state(id, plan, start)` — writes and returns `loop/<plan>/STATE` for the worker brief.
- `estimate(scope, provider, model, effort)` — sample count and medians once
  `MIN_ESTIMATE_RUNS` (5) comparable turns exist.

## Flow
1. `kernel::session` measures a turn from the prompt's send; the end (or interruption) builds a
   `TurnRecord` from what the backend reported, with the quota share from the account's
   pre-turn baseline and a post-turn reading.
2. A chat's record is saved on the blocking pool; a failed save is an Activity notice. A Council
   turn is not saved here: Council logs `turn_finished` in its own run log.
3. The record also reaches the UI through `Session::last_run()` and the feed's `Item::End.record`;
   `Session::turn_metrics()` is the running turn's.
4. The plan runner saves each attempt as step `<plan>-<index>`; a retry replaces the entry with
   metrics accumulated over all attempts. The checkpoint is saved before dispatch and before an
   attempt's result is published.
5. `STATE` walks the steps' records: the verified HEAD starts at the approved SHA and advances
   through each step with a passing gate, a report and no failure; it stops at the first
   unfinished step and adds the token budget and observed limit shares.
6. `estimate` reads turns that ended with `EndTurn` and match scope, provider, actual model and
   effort; the duration median needs 5 samples, and each quota window needs 5 of its own.

## Gotchas
- A quota share is the account's utilization change across the turn, so other use of the account
  counts. It needs both readings in the same window with the same reset and no decrease;
  otherwise the share is absent, never zero.
- Tokens, model and cost are absent when the provider reported none; an interrupted turn still
  keeps its model and duration.
- Records without `scope` or `step` load fine; only scoped successful turns feed estimates.
- Claude and Codex records from before 0.9.4 lack the cache. `usage::backfill_once` fills them from the
  agents' own logs when the calls add up to the record; the others show `cost unknown`.
- Run records and plan state live in the git common directory, so all linked worktrees share them.
- Ids are ASCII letters, digits and `-`; anything else is refused.

## Tests
- `crates/core/src/run_record.rs`: `plan_state_projects_saved_attempts_into_the_common_git_dir`,
  `shares_require_both_samples_in_the_same_window`,
  `estimates_use_five_matching_completed_runs_per_measurement`,
  `turns_and_steps_follow_the_common_git_dir_and_a_step_can_be_updated`.
- Kernel: `failed_and_interrupted_turns_keep_the_metrics_the_backend_reported`
  (`crates/kernel/src/session/tests.rs`).
- Run: `cargo test -p detached-core run_record`.
