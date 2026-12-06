---
checked: 2026-12-07
covers:
  - crates/core/src/os/sleep.rs
  - crates/kernel/src/keep_awake.rs
  - crates/app/src/settings/agents.rs
---
# crates/core/src/os/sleep.rs

## Purpose
Keeps the host from idle-sleeping through a running turn, a pending ask or a local plan loop, even
when the host is windowless. Settings › Agents › Keep awake sets the policy.

## Public API
- `KeepAwake` — `Auto` (default), `On`, `Off`, saved lowercase in the `keepAwake` block
  (`KeepAwake::BLOCK`); `KeepAwake::read(settings)` falls back to Auto on a missing or bad value.
- `IdleSleepInhibitor::acquire()` — an owned OS inhibitor or an error; dropping it releases it.
- Kernel: `kernel::agents::Edit::KeepAwake(mode)` through `Scope::edit_agents` saves the mode on
  the serving host; `keep_awake::session_active` and `refresh` feed the policy.

## Flow
1. A session observer marks it active while it is busy or has pending replies and has not ended;
   a plan loop's start and end call `refresh`.
2. `refresh` wants the inhibitor when the mode is On, or Auto with an active session or a running
   local plan loop (between turns, at its gate, waiting for a quota reset); Off never.
3. A change of want reconciles on the blocking pool: acquire or drop the one shared inhibitor.
4. macOS holds an IOKit `PreventUserIdleSystemSleep` assertion; Linux holds the fd returned by
   logind's `Inhibit("idle", …, "block")` on the system bus.
5. On quit the host clears its want and releases the inhibitor before exiting; the OS reclaims
   either handle on process exit anyway, crash included.

## Gotchas
- Only idle sleep is blocked: a sleep the user asks for still happens.
- Linux needs a system bus with logind; an acquire failure while still wanted shows in Activity.
  Other platforms always fail to acquire.
- Remote clients show and edit the host's mode (`Settings::in_scope`), never their own.
- Tests never acquire: `refresh` returns before reconciling under `cx.is_test()`, and checks use
  `keep_awake::requested`.

## Tests
- Core: `keep_awake_defaults_to_auto_and_round_trips` (`crates/core/src/os/sleep.rs`).
- Kernel: `keep_awake_is_changed_on_the_serving_host` (`crates/kernel/src/keep_awake.rs`);
  `keep_awake_tracks_turns_and_mode_changes_without_a_window`,
  `a_plan_retries_a_failed_gate_in_place_then_dispatches_a_fresh_worker`,
  `a_plan_waits_for_its_quota_reset_then_yields_to_chat` (`crates/kernel/src/session/tests.rs`);
  `an_auto_chat_waits_for_a_saved_limit_reset_then_goes_on` (`session/tests/resilience.rs`).
- UI: `keep_awake_defaults_to_auto_and_saves_each_mode` (`crates/app/tests/settings.rs`).
- Run: `cargo test -p detached-core keep_awake`, `cargo test -p detached-kernel keep_awake`.
