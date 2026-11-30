---
covers:
  - crates/kernel/src/council/live.rs
---
# kernel::council::live

## Purpose
Runs Council stages for the app's Council views. Starts and observes participants through
`kernel::session`, and uses `core::council::run` to prepare and clean up their trees.

## Public API
- `Council`, `Phase`, `Live`, `Status` — the live run and its participants.
- `start(Start, cx)` — returns the run entity while it prepares.
- `all(cx)` — lists the run entities.
- `find(cx, repo, task, run)` — looks up a run entity.
- `observe_runs(cx)` — subscribes to changes in the run registry.
- `Council::cancel(cx)` — stops preparation or starts teardown.
- `Council::resume(cx)` — continues an online, paused run.
- `Council::retry(name, cx)` — queues a degraded participant in the current stage.
- `Council::tokens(cx)` — total usage, including running turns.
- `title(Start)`, `Council::title()`, `ended(End)` — labels for the run and its outcome.
- `limits(cx)` — reads the Council settings snapshot.
- `change(cx, f)` — updates Council settings.
- `preview(Start, cx)` — prepares the information shown before a run.
- `accept(Preview, cx)` — accepts the trust files shown in the preview.
- `merge(repo, task, run, subject, branch, cx)` — fast-forwards the subject to a kept branch.
- `discard(repo, task, run, branch, cx)` — deletes a kept branch and its worktree.
- `dispose(keys, disposition, reason, cx)` — records the owner's disposition of a finding.
- `close_interrupted(repo, task, run, cx)` — cleans up an interrupted run and records its end.

## Flow
1. `start` prepares the run off the UI thread and calls the direct backend for its sandbox probe.
   The scheduler opens queued participants while the session cap has room and advances when the
   stage and its checks finish.
2. Each attempt has a dedicated CLI and an exit guard registered before startup
   (`crates/kernel/src/council/live.rs:530`). The backend retains the guard through shutdown.
3. The observer appends a `turn_finished` event per participant turn with its attempt number, model,
   tokens, duration and available limit shares. The last record also updates the participant row.
4. `end` closes active sessions, records interrupted turns, and waits for the exit guards of every
   attempt, including participants still starting and those closed in an earlier stage or retry.
5. Teardown checks what the finders left, cleans up the trees, and records the run's outcome and any
   gate decision.

## Gotchas
- The run stays in `Ending` until the CLIs are reaped. On Windows, exit also waits for the process
  job to empty (`crates/core/src/proc.rs:155`).
- The untrusted root lock stays held until the queued record writes finish.
- The direct backend caches sandbox passes in the cache directory. The fingerprint includes the
  Detached and CLI versions, CLI path, boot identifier, environment, helper binaries and Linux
  namespace settings. A sandbox failure during a run forces a fresh probe
  (`crates/core/src/claude/probe.rs`, `crates/kernel/src/council/live.rs:952`).
- On a rate-limited turn, Council waits until the backend's future reset if available. Without
  a reset it waits 5, 15 and 30 minutes before asking the owner. Exhausted extra usage without a
  reset waits for the owner (`crates/kernel/src/council/live.rs:1000`).

## Tests
- `crates/kernel/src/council/tests.rs` covers cancellation with running and retired participants,
  both of whose CLIs must release their live-file locks before the run ends. The gate test replays
  a participant's turn metrics and the gate decision from disk.
- Rate-limit tests advance the GPUI clock through a reported reset and the fallback back-off.
- Run with `cargo test -p detached-kernel council::`.
