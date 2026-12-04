---
checked: 2026-12-04
---
# crates/core/src/os/sleep.rs

## Purpose

Detached can prevent the host from sleeping through a running turn or a pending approval, including
when the host is windowless. Settings › Agents controls the policy.

## Public API

- `KeepAwake` defines the Auto, On and Off values in the `keepAwake` settings block.
- `KeepAwake::read(settings)` reads the saved mode and defaults to Auto.
- `IdleSleepInhibitor::acquire()` returns an owned OS inhibitor or a core error. Drop releases it.
- `Scope::edit_agents(cx, Edit::KeepAwake(mode))` saves the mode on the serving kernel.

## Flow

1. Auto holds one inhibitor across all live sessions with a running or queued turn or a pending
   ask. An active local plan loop also holds it between turns, through its gate, and while waiting
   for a quota reset. On holds it for the lifetime of the host. Off releases it.
2. Session notifications and release callbacks update the host's active set. The kernel reconciles
   the set with its settings snapshot on the blocking pool. Remote clients display the saved mode
   from the host settings projection.
3. macOS holds an IOKit `PreventUserIdleSystemSleep` assertion. Linux holds the close-on-exec
   file descriptor returned by logind's `Inhibit("idle", …, "block")`.
4. On quit, the host clears its request and drops the inhibitor. The OS reclaims either handle
   on process exit, including after a crash.

## Gotchas

- User-requested sleep still works. The inhibitor covers idle system sleep.
- Linux requires a system bus with logind. Acquisition failures appear through Activity.

## Tests

Core tests cover defaulting and persistence. The windowless kernel test covers concurrent turns,
waiting asks, mode changes, session release and quit. Plan-loop tests hold a gate open and wait
for a quota reset with every agent idle. The loopback test changes the host policy and
checks the mirrored settings. The Settings UI test exercises the three
choices. These tests use the policy without changing the test machine's power state.
