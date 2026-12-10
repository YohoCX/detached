---
checked: 2026-12-07
covers:
  - crates/core/src/processes/gate.rs
  - crates/core/src/processes.rs
  - crates/core/src/council/marks.rs
---
# core::processes::gate

## Purpose
Runs a checkout's defined `check` process for an agent (`gate`), a plan step or Review, and saves
its failure summary, a failing-set fingerprint and the redacted log.

## Public API
- `NAME` — `"check"`, the defined process the gate runs.
- `run(state, repo, op)` — an agent's check under an op id; needs `agents = "start"`.
- `run_on(…, branch, head, cancel)` — a plan step's check; the checkout must be clean at that
  branch and head at start and end, with the definition unchanged.
- `run_once_on(…, dispatch, cancel)` — `run_on` that reuses the dispatch's saved result, and runs
  with Git transports disabled.
- `Report` — exit code, summary, `failing_set`, `log_id`, `log_path`.
- `status(state, repo, branch, head)` — `Unconfigured`, `Needed`, `Passed` or `Failed(summary)`
  from the last saved result.
- `log(state, repo, id, offset)` → `LogPage { text, next_offset }`, 64 KiB pages; needs `agents`
  at least `read`.

## Flow
1. Take the checkout's lock (one check per checkout) and load `check` from the process store.
2. `processes::start_run` refuses an untrusted checkout for `check` (and for plan-step
   processes): `council::marks::checkout` needs a registered, non-detached checkout on a branch
   marked trusted or whose upstream is the owner's own; a linked worktree may use the main
   checkout's marks, matched by canonical path.
3. Output lines (the PTY runner's redacted text) are spooled to a temp file in
   `data/gate-logs/<sha256 of the canonical repo path>/`; the exit code decides success.
4. On failure, `summarize` keeps diagnostic lines with nearby stack frames, or a bounded tail of
   unrecognized output; the fingerprint hashes the sorted, deduplicated failing test names, or
   the diagnostics when none are recognized.
5. The log is persisted as `gate-<16 chars>`; that name is the `log_id`.
6. When the tree was clean on the same branch and head at start and end and the definition is
   unchanged, the result goes to `latest.json` (and `dispatch-<id>.json` for a plan dispatch).
7. The kernel's callers (an agent's `gate`, a plan step, Review's Check) publish
   `On::Status(checkout)` when the run ends, so Review's preview rereads the result.

## Gotchas
- `status` and the dispatch reuse match on branch, head and a hash of the definition's command,
  folder and profile; any change means `Needed` or a "changed" error.
- Review runs through `run_for_review`, which skips the `agents` requirement but not trust.
- A shared definition must be accepted in Sharing before it loads.
- A failed check is a normal `Report`; only the caller's cancel returns `Cancelled`.
- `log` refuses a line over 64 KiB and any id not shaped `gate-<16 alphanumerics>`.

## Tests
- `crates/core/src/processes/gate.rs`: `a_check_runs_only_on_a_trusted_checkout_and_respects_agent_access`,
  `a_failed_check_reports_early_failures_and_keeps_the_redacted_log`,
  `summary_keeps_tracebacks_and_bounds_unrecognized_output`,
  `the_failing_set_ignores_order_repetition_and_test_runner_timing`.
- Run: `cargo test -p detached-core gate`.
