---
checked: 2026-12-07
---
# crates/core/src/limits.rs

## Purpose

Saves agents' quota windows in `limits.json` in the data directory, per provider and account,
for turn records, limit waits and the rail and composer meters.

## Public API

- `Snapshot::load(core)`; `windows(provider, account)`; `current(provider)` for the last account.
- `select(core, provider, account)` sets the current account; `record(...)` merges new readings
  through `merge(saved, windows)`, which says whether anything changed.
- `reset(windows, now)`: the latest reset among full windows.
- `session::limits::get(cx, scope)` is the scoped resource; `supported(provider, scope, cx)` checks
  that workspace's configured backend.
- `ui::quota_meter(limit, layout, cx)` draws a rail, inline or More-menu reading.

## Flow

1. A session's event callback selects the account on open and records each non-empty report
   before the kernel sees it; each write replaces the file atomically under `limits_lock`.
2. The resource reads the serving machine's store, reloads on its signal and every minute while
   visible, so readings age on screen.
3. The meter is amber at 90% used and dims readings over 30 minutes old; its tooltip gives the age
   and reset.
4. A turn starts from the saved windows and merges pre- and post-turn readings. An Auto or Full
   chat or worker that fails on a limit waits for the reported reset, else the saved one.

## Gotchas

- Account key: email, else plan, else the provider's default slot.
- An older reading never replaces a newer one; other windows keep theirs; an empty report
  changes nothing.
- Claude's windows come from the CLI's `get_usage` request, which some versions lack.

## Tests

Core: provider and account isolation, reload. Kernel: `host_limits_reload_without_an_open_chat`,
`codex_uses_same_account_windows_for_turn_share_and_the_quota_resource`,
`a_plan_sleeps_to_a_reset_reported_by_an_earlier_chat`. UI (`crates/ui`): `quota_meter.rs`'s unit
test. App: `crates/app/tests/shell_overview.rs`. Run `cargo test -p detached-core limits::`.
