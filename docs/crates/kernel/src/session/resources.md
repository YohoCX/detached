---
checked: 2026-12-02
---
# crates/kernel/src/session/resources.rs

## Purpose

Sample CPU and memory for agent process trees and publish the readings to the session room
and Working now.

## Public API

- `Resources::global(cx)` returns the entity the room and right rail observe for new readings.
- `Session::resources(cx)` returns an optional `Usage` for a running turn or background task.
  Its `shared` flag says whether several open sessions use the sampled process tree.

## Flow

1. `Proc::spawn_guarded` captures the child's PID and OS start time before starting its reaper.
   The backend exposes that identity through `backend::Session::process_tree`.
2. One kernel loop samples distinct working trees through `blocking::run`. It samples immediately
   on starting, then waits three seconds between passes. It stops when there are no working trees.
3. Linux reads one snapshot of `/proc/<pid>/stat` for the batch. macOS walks each tree with
   `proc_listchildpids` and reads CPU and physical footprint with `proc_pid_rusage`. CPU ticks
   are scaled using the host's Mach timebase.
4. The room puts the reading on the agent's Running or Needs you card. Working now puts it
   on the live turn card. Open chats, workers, Council participants and Fix agents use the
   same widget. A host subscription carries its readings in the session snapshots, including
   workers without an open chat. Council participants carry their readings with the run. Stop
   goes back to the serving kernel by session-entry ID.

## Gotchas

- The first reading includes memory. CPU appears from the second reading, using live processes
  present in both samples. 100% equals one fully used logical core. Work completed by a process
  between samples can be missed.
- Linux adds resident bytes across the tree, so shared pages can contribute to more than one
  process's total. macOS adds each process's physical footprint.
- A shared adapter reports its whole tree. The reading is labeled Shared while several open
  sessions use it. A missing or reused root PID leaves the reading unavailable.

## Tests

- `crates/core/src/os/process.rs` checks a live parent and child, PID reuse, multicore CPU
  calculation and parsing Linux procfs fields.
- `crates/kernel/src/session/tests.rs` checks the first two samples while a turn waits,
  shared and dedicated trees, clearing the reading when a session ends, and an unattached
  worker's reading and Stop through loopback.
- `crates/app/tests/session_room.rs` checks the labels in the room and Working now and their
  disappearance after Stop.
