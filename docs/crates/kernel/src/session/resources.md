---
checked: 2026-12-26
covers:
  - crates/kernel/src/session/resources.rs
  - crates/core/src/os/process.rs
  - crates/kernel/src/workset/load.rs
  - crates/app/src/sessions/team/load.rs
---
# crates/kernel/src/session/resources.rs

## Purpose

Sample CPU and memory of the process trees of a mission's agents while someone looks at them.

## Public API

- `workset::load::get(cx, scope, mission)` is the polled resource of a mission's `Load`: the
  `Usage` of each agent by its entry (none where the system does not tell) and `all`, their sum
  with each process counted once. Agents are its chats, their workers, the seats of its Councils
  and the repairs after them, idle ones too while their process lives.
- `shared` says several open sessions use the same process tree. A `partial` reading means
  an attributable process or CPU delta was unavailable.
- `Session::resources(cx)` is what a host that is older tells of a working session.

## Flow

1. `Proc::spawn_guarded` records the child's PID and OS start time as a `ProcessTree`; backends
   expose it through `backend::Session::process_tree`.
2. `Scope::mission_load` asks the mission's machine (`WorksetQuery::Load`, level 1). There
   `resources::load` samples on demand off the main thread; a `ProcessSampler` for each mission
   keeps the counters the next CPU reading is taken from.
3. Linux reads `/proc/<pid>/stat` once per pass. macOS walks each tree with `proc_listchildpids`,
   reads CPU and physical footprint with `proc_pid_rusage` and scales ticks by the Mach timebase.
4. `Team::read_uses` takes an interest as Team is drawn, read again every three seconds, and lets
   it go when a reading finds that the one before it was never drawn: a tool out of sight stays
   mounted.
5. `watch` still samples the working sessions for the feed while a Detached of an older level is
   connected (`remote::feeds_older`): it cannot ask, and reads them from the session snapshots.

## Gotchas

- Accounting includes descendants and reparented members of a session or group owned by the
  root. Membership in the host's session or group never attributes peers. The sampler visits
  descendants of known unreadable nodes and deduplicates by process identity.
- The first reading has memory only; CPU needs two samples no more than 30 s apart and counts
  processes present in both. 100% is one logical core; a process that lives between samples is missed.
- Linux sums resident bytes, so shared pages count more than once; macOS sums physical footprint.
- A shared adapter reports its whole tree, labelled Shared. A missing or reused root PID gives no
  reading.

## Tests

- `crates/core/src/os/process.rs`: `walks_descendants_and_refuses_a_reused_root`,
  `cpu_uses_matching_processes_and_can_exceed_one_core`, `samples_a_live_root_and_its_child`,
  `stat_parses_names_and_reads_only_the_process_counters`.
- `crates/kernel/src/session/tests.rs`:
  `what_agents_use_is_read_when_asked_for_and_told_only_to_an_older_detached`; a host's reading in
  `a_worker_uses_its_worktree_and_group_and_keeps_its_final_report`, a Council's in
  `a_host_council_ticks_without_clients_and_replays_its_record_on_reconnect`.
- `crates/app/tests/mission/agents.rs`: the rows, the sum, what is read out of sight, an older host.
- Run: `make check`, or `cargo test -p detached-kernel what_agents_use`.
