---
checked: 2026-12-25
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
Runs Council rounds: participants as `kernel::session` sessions, stages in the mode's order,
trees prepared and torn down by `core::council::run`. The serving kernel owns each run
independently of windows and subscribers; clients see a mirror.

## Public API
- `Council`, `Phase`, `Live`, `Status` — a run and its participants; `Council::events()` is the
  record in append order.
- `start(Start, cx)`, `preview`, `accept`, `all`/`all_in`, `find`/`find_in`, `observe_runs` — local runs.
- `Council::cancel`, `resume`, `retry(name)`, `tokens`; `merge`, `discard`, `dispose`
  — controls and record writes; `limits`/`change` — Council settings.
- `launch::start(cx, session, act)` — an agent's `council` act; asks first unless the setting allows.
  A live or recorded run on the same task, head, mode, depth, lenses and participants is reused instead. The
  asking session joins `Council::askers`, which get `summary` in their inbox when the run ends or
  fails to start, and which `councils` in `detached_read` filters by (a worker reads its conductor's).
- `Scope::start_council`, `council_action` (`CouncilAction`), `preview_council`, `accept_council`,
  `mark_council_branch`, `council_history` — the same on the serving kernel, by `CouncilRef`.
- `Scope::preview_fix` and `fix_action` (`FixAction`) — a finding's Fix by `FindingRef`.
- `rounds`, `rounds_view`, `refresh` (`council.rs`) — history as a scoped resource.

## Flow
1. `start` prepares the run off the UI thread, including the direct backend's sandbox probe. The
   scheduler opens queued participants while `session::room` has a place: the owner's "Up to N" counts
   participants and workers over the whole app, chats never. It advances when a stage and its checks finish.
2. Every attempt gets its own CLI and an exit guard kept in `exits`, through retries and closes.
   `Start::who` (`core::council::seats::Choice`) is laid over the mode's seats, the verifier and the one who merges
   included; the record keeps it, and the next round takes the same people. `preview` says in `fault` why a choice
   cannot be, and neither the form nor an agent's `council` starts one then.
3. Each turn appends a `TurnFinished` event (attempt, model, tokens, duration, limit shares).
   A finder that found nothing and whose every command was refused, over all its attempts, has failed
   (`saw_nothing`).
4. `end` enters `Ending`, closes sessions, awaits every exit guard, then `run::teardown` keeps or
   removes trees and the run records `RunEnded`.
5. Clients get `mirror::Projection` (each run's events and participant display state) and then
   `Patch`es with the event suffix from an offset; a fresh subscription replays and reuses the entity.
6. A persisted run or stage change invalidates the scoped history; the host computes it.
7. Fixes: the serving kernel resolves the finding and latest Fix from the record, checks the
   subject head and trust before starting the agent; merge needs the reviewed commit and its
   re-check; discard waits for a working Fix's agent before removing its worktree.
8. How a run ended is `State::ending` in core and its words `ended`: `Failed` when no finder reported,
   `Incomplete` when some did not. Every list, card, message and hook reads these.
9. At its start a run takes the size of the change at the rounds before it (`track::growth`). When every
   round of fixes made it bigger and something is left to mend, the summary tells the asker to stop fixing
   and to ask the owner.

## Gotchas
- A run stays in `Ending` until every CLI is reaped.
- The prepared run, which holds the untrusted root's lock, is released only after queued record
  writes flush.
- Fix actions on one finding exclude each other; different findings run in parallel.
- Controls act only on local runs; mirrored entities have no sessions, timers or record writes.
- The sandbox probe result is cached in `cache_dir/sandbox-probe`. A sandbox failure mid-run
  reprobes: trusted verifiers continue unsandboxed, an untrusted run fails (`Council::reprobe`).
- A rate limit or a used up quota pauses until the reset, as reported or as the saved limits tell, else
  for 5, 15, 30 minutes, then until the owner's `Go on`; it costs no attempt. Out of extra usage pauses
  for the owner (`Council::back_off`). The waits follow the wall clock (`clock::until`).
- Claude participants keep their prompt cache for five minutes (`Spec::council`), chats do not.

## Tests
- `crates/kernel/src/council/tests.rs`: `cancel_waits_for_running_and_retired_participants_before_teardown`,
  `a_council_and_the_tasks_of_missions_share_the_owner_s_limit`, rate-limit tests on `clock::pass`,
  `a_host_council_ticks_without_clients_and_replays_its_record_on_reconnect`.
- `crates/kernel/src/council/tests/fixes.rs` (parallel Fixes, host discard), `tests/launch.rs`
  (`a_council_s_result_reaches_its_asker_s_inbox_and_a_repeat_call_reuses_the_run`).
- `crates/app/tests/person/council.rs`: Councils through the screen, on another machine too.
- Run: `cargo test -p detached-kernel council`.
