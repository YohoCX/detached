---
covers:
  - crates/core/src/processes/gate.rs
  - crates/core/src/processes.rs
  - crates/core/src/council/marks.rs
---
# core::processes::gate

## Purpose
Runs a checkout's configured check for the host and saves its diagnostics and redacted log.

## Public API
- `NAME` is `check`, the name to use in Processes or in a `check.toml` definition.
- `run(state, repo, op)` waits for the check and returns a `Report` or a launch, capture or
  cancellation error.
- `run_on(state, repo, branch, head, cancel)` runs a plan step's check against the given clean
  stage commit and requires the checkout and definition to match at completion.
- `run_once_on` also takes a dispatch id and reuses its recorded result when the checkout and
  check definition still match. It disables Git transports in the check's environment.
- `Report` carries the exit code, the failure summary, a failing-set fingerprint when available,
  and the log's id and path.
- `status(state, repo, branch, head)` reports whether a configured check passed or failed
  for that clean checkout, or whether it still needs to run.
- `log(state, repo, id, offset)` reads the checkout's log if its definition allows agent reads.
- `LogPage` carries the text and the next byte offset, if more log text follows.

## Flow
1. Load `check` through the process store and require `agents = "start"`. Configure its
   command, working folder and env profile in Processes.
2. The process runner checks the active branch against the existing subject trust rules.
   Linked worktrees can use the main checkout's marks, matched by canonical path so a
   symlinked alias counts. A detached checkout is refused.
   The rule also applies to manual starts of `check`. See `crates/core/src/council/marks.rs:184`.
3. The PTY runner spools its usual plain-text, redacted lines to a file on the host. The
   exit code determines success. A failure summary keeps diagnostic lines and nearby stack
   frames, with a short tail for output it cannot recognize. The fingerprint uses a sorted,
   deduplicated set of recognized failing test names or, when no names are found, diagnostics
   from the full captured output.
4. Publish the complete captured log under `data/gate-logs`. Its id identifies this run
   across subsequent checks. A plan dispatch saves its result alongside the log so startup
   recovery can reuse it.
5. Review uses the last result if the tree was clean on the same branch and commit at the
   start and end of the run. The recorded command, working folder and profile must match the
   current definition. An owner-started check uses the same trust rule and log capture.

## Gotchas
- The definition must be accepted in Sharing if it comes from an unaccepted shared item.
- The log retains every line the process reader emits, including its usual long-line cuts.
  Scoped tool reads return up to 64 KiB at a time.
- A failed check has a normal report. A check interrupted by the caller returns cancellation.

## Tests
- `crates/core/src/processes/gate.rs` covers checkout and upstream trust, agent access,
  cancellation before launch, early failure and stack excerpts, redaction, complete log paging
  and fingerprints that survive changes in test order and timing.
