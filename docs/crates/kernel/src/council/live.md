---
covers:
  - crates/kernel/src/council/live.rs
  - crates/kernel/src/council/live/mirror.rs
  - crates/kernel/src/council/launch.rs
  - crates/kernel/src/council/fixes.rs
  - crates/kernel/src/calls/review.rs
  - crates/kernel/src/council.rs
  - crates/kernel/src/calls/council.rs
---
# kernel::council::live

## Purpose
Runs Council stages for the app's Council views. Starts and observes participants through
`kernel::session` and uses `core::council::run` to prepare and clean up their trees.
The serving kernel retains each run independently of the windows and subscribers.

## Public API
- `Council`, `Phase`, `Live`, `Status` — the live run and its participants.
- `start(Start, cx)` — returns the run entity while it prepares.
- `all(cx)` and `find(cx, repo, task, run)` — read Council entities in the active workspace.
  `all_in` and `find_in` take a captured workspace.
- `Council::events()` — exposes the live record in append order.
- `Scope::start_council` — submits a run on the serving kernel and returns its `CouncilRef`.
- `Scope::council_action` — stops or resumes a run, retries a participant, records a finding
  disposition, or closes an interrupted record.
- `Scope::preview_council`, `accept_council` and `mark_council_branch` — run the form's checkout
  preview and trust actions on the serving kernel.
- `Scope::preview_fix` loads a verified finding's brief and subject preview by record ID.
  `Scope::fix_action` starts, re-checks, merges or discards its Fix on the serving kernel.
- `Scope::council_history` — reads imported rounds and replayed records on the serving kernel.
  `rounds_view` shares that read through the workspace's resource cache.
- `observe_runs(cx)` — subscribes to changes in the run registry.
- `Council::cancel(cx)` — stops preparation or starts teardown.
- `Council::resume(cx)` — continues an online, paused run.
- `Council::retry(name, cx)` — queues a degraded participant in the current stage.
- `Council::tokens(cx)` — total usage, including running turns.
- `Live::activity(cx)` — a working participant's entry ID and resource sample, local or mirrored.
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
2. Each attempt has a dedicated CLI and an exit guard registered before startup.
   The backend retains the guard through shutdown.
3. The observer appends a `turn_finished` event per participant turn with its attempt number, model,
   tokens, duration and available limit shares. The last record also updates the participant row.
4. `end` closes active sessions, records interrupted turns, and waits for the exit guards of every
   attempt, including participants still starting and those closed in an earlier stage or retry.
5. Teardown checks what the finders left, cleans up the trees, and records the run's outcome and any
   gate decision.
6. The subscription sends a snapshot with each run's ordered events and participant display
   state, including each working participant's entry and resource sample. Updates add the next
   event suffix. The client applies it at the recorded offset and
   reuses the run entity when a fresh subscription replays the full record.
7. A persisted run or stage change invalidates the scoped history resource. The host computes
   history, including the imported rounds and comparisons, from its own checkout.
8. The serving kernel resolves the finding and latest Fix from the Council record. It validates
   the subject head and trust files before starting the agent. Merge checks the reviewed Fix
   commit and its re-check. Discard waits for a working Fix's agent to exit before removing its
   worktree. The host publishes the Fix phase, Waiting row and Activity operations.

## Gotchas
- The run stays in `Ending` until the CLIs are reaped. On Windows, exit also waits for the process
  job to empty (`crates/core/src/proc.rs:163`).
- The untrusted root lock stays held until the queued record writes finish.
- Fix actions on the same finding exclude one another until their work and record update finish.
  Different findings can run in parallel.
- Named controls resolve a stable run ID in the captured workspace. Passive Council entities
  have no participant sessions and do not start timers or write records.
- The direct backend caches sandbox passes in the cache directory. The fingerprint includes the
  Detached and CLI versions, CLI path, boot identifier, environment, helper binaries and Linux
  namespace settings. A sandbox failure during a run forces a fresh probe
  (`crates/core/src/claude/probe.rs`, `Council::reprobe`).
- On a rate-limited turn, Council waits until the backend's future reset if available. Without
  a reset it waits 5, 15 and 30 minutes before asking the owner. Exhausted extra usage without a
  reset waits for the owner (`Council::back_off`).

## Tests
- `crates/kernel/src/council/tests.rs` covers cancellation with running and retired participants,
  both of whose CLIs must release their live-file locks before the run ends. The gate test replays
  a participant's turn metrics and the gate decision from disk.
- Rate-limit tests advance the GPUI clock through a reported reset and the fallback back-off.
- The loopback test in `crates/kernel/src/council/tests.rs` advances a stalled fake run with
  no clients, then checks the mirrored participant activity, the reconnected entity, event order,
  persisted history and remote Stop.
- `crates/kernel/src/council/tests/fixes.rs` covers concurrent Fixes, stale starts, and the
  host and client Waiting and Activity updates during a discard.
- `crates/app/tests/council.rs` opens a host round from the Council list over loopback.
