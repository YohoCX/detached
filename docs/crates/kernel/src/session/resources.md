---
checked: 2026-12-07
covers:
  - crates/kernel/src/session/resources.rs
  - crates/core/src/os/process.rs
  - crates/app/src/ui/agent_resources.rs
  - crates/app/src/sessions/overview/activity.rs
  - crates/app/src/shell/rails.rs
---
# crates/kernel/src/session/resources.rs

## Purpose

Sample CPU and memory of working agents' process trees and publish them to the session room and
Working now.

## Public API

- `Resources::global(cx)` is the entity the room, the right rail and the host feed observe.
- `Session::resources(cx)` is the `Usage` of a working session (mirrored for a remote one);
  `shared` says several open sessions use the same process tree. A `partial` reading means
  an attributable process or CPU delta was unavailable.

## Flow

1. `Proc::spawn_guarded` records the child's PID and OS start time as a `ProcessTree`; backends
   expose it through `backend::Session::process_tree`.
2. `watch` runs one loop over the distinct trees of working sessions: `ProcessSampler::sample`
   on `blocking::run`, at once and then every three seconds. It stops and clears when none work.
3. Linux reads `/proc/<pid>/stat` once per pass. macOS walks each tree with `proc_listchildpids`,
   reads CPU and physical footprint with `proc_pid_rusage` and scales ticks by the Mach timebase.
4. `ui::agent_resources` draws the reading on room cards (`overview/activity.rs`) and the Working
   now turn card (`shell/rails.rs`). Host subscriptions carry readings in session snapshots,
   including workers without an open chat.

## Gotchas

- Accounting includes descendants and reparented members of a session or group owned by the
  root. Membership in the host's session or group never attributes peers. The sampler visits
  descendants of known unreadable nodes and deduplicates by process identity.
- The first reading has memory only; CPU needs two samples and counts processes present in
  both. 100% is one logical core; a process that lives between samples is missed.
- Linux sums resident bytes, so shared pages count more than once; macOS sums physical footprint.
- A shared adapter reports its whole tree, labelled Shared. A missing or reused root PID gives no
  reading.

## Tests

- `crates/core/src/os/process.rs`: `walks_descendants_and_refuses_a_reused_root`,
  `cpu_uses_matching_processes_and_can_exceed_one_core`, `samples_a_live_root_and_its_child`,
  `stat_parses_names_and_reads_only_the_process_counters`.
- `crates/kernel/src/session/tests.rs`: `resources_follow_the_working_process_tree`; a mirrored
  worker's reading in `a_worker_uses_its_worktree_and_group_and_keeps_its_final_report`.
- `crates/app/tests/session_room.rs`: `agent_resources_show_in_the_room_and_working_now`.
- Run: `make check`, or `cargo test -p detached-kernel resources`.
