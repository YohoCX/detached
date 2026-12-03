---
checked: 2026-12-02
---
# crates/core/src/limits.rs

## Purpose

Stores reported agent quota windows in the app's data directory. The kernel uses these
readings for turn records and plan retries and shares them with the rail and composer.

## Public API

- `Snapshot::load(core)` reads `limits.json` and starts empty when the file is absent.
- `Snapshot::windows(provider, account)` returns that account's saved `backend::Limit` windows.
- `Snapshot::current(provider)` returns windows for the provider's last opened account.
- `select(core, provider, account)` updates the provider's current account.
- `record(core, provider, account, windows)` saves the last observed value for each named window.
- `merge(saved, windows)` folds newer readings into a baseline and returns whether it changed.
- `session::limits::get(cx, scope)` returns the shared resource for a workspace.
- `session::limits::supported(provider, scope, cx)` checks the enabled provider's configured
  backend through that workspace's settings.
- `ui::quota_meter(limit, layout, cx)` draws a rail, inline or More-menu reading using theme tokens.

## Flow

1. A session on a limit-capable backend selects the account from its open event.
2. The session's event callback saves reported windows before forwarding the update to the
   kernel. The file is atomically replaced under the state's write lock.
3. The rail and composer hold interests in the same scoped quota resource. Its named call reads
   the serving machine's store. That machine signals quota updates to subscribed clients, and
   the resource also reloads once a minute with the window visible so readings age on screen. Both use the
   same meter, which shows amber at 10 % remaining or less and dims readings over 30 minutes
   old. The tooltip includes the age of a dimmed reading and the reset, when supplied.
4. A turn reads its starting quota from the store. A newer pre-turn reading and the
   post-turn reading go through the same store. The loop also reads it when a quota failure
   omits a reset. Auto and Full chats and their workers prefer the reported reset, then check
   their account’s saved full windows. They wait until the latest known reset on the wall clock.

## Gotchas

- Accounts use the reported email when available, the reported plan otherwise, or the
  provider's default slot when the backend supplies no account metadata.
- A partial report keeps the observations and read times of other windows. An empty
  report keeps the previous readings. A backend with no limit capability shows no meters.
- Claude's windows come from its CLI's usage request, which some CLI versions lack.

## Tests

Core tests cover account and provider isolation, reloading from disk and older samples arriving
late. Kernel tests cover Codex turn shares from the same windows as the quota resource and a plan
retry using a saved reset. The loopback test checks updates from the host with no chat open and a
separate local reading. `crates/app/tests/shell_overview.rs` checks saved limits in the rail with
no open chat, an older reading's age, and a backend without quota support.
