# Refreshing accounts, revoked checks, rearmed watches and environment overrides

2026-12-29

## Login scans switch the active account and force a fresh probe

Logging in to a second account on the same CLI version left the saved account and exhausted limits from the old account
on screen, so the agent stayed unavailable until a session opened.

- `adapters::login_probe` also parses the logged-in account when the CLI prints it, reusing `claude::account` instead of
  keeping a second parser.
- `agents::scan` selects a changed account in `limits.json` at once. `agents::apply` forces a re-probe via
  `session::probe::start_provider_with` whenever login moves from logged out to logged in or the probed account differs
  from the cached one.
- A forced probe bypasses the CLI version stamp, saves the new account and any fresh limits returned during open,
  selects that account in `limits.json`, and emits `invalidate::limits_changed`.
- Rejected: probing on every scan regardless of stamp (spawns CLIs repeatedly even when nothing changed); parsing auth
  JSON separately in `adapters::probe` (duplicates `claude::account`).
- Held by: `adapters::login_probe`, `agents::scan`, `agents::apply`, `session::probe::start_provider_with`.
- Watched by: `kernel` `agents::tests::logging_in_to_another_account_updates_account_and_limits` and `core`
  `adapters::probe::tests::login_status_uses_claudes_json_and_codexs_exit_code_and_output`.

To look at: CLIs whose login check prints no account name (Codex, Antigravity) still only refresh on an account switch
if a logged-out scan happens in between or once a session opens. A forced probe also emits `limits_changed` even when
the user logged back into the same account.

## Rearm OS file watches only after a long absence

When the OS dropped file watches after sleep, re-setting the same watch list on window activation returned early at
`*old == new` in `Inner::apply` and left file watching dead.

- `watch::Watcher::rearm` clears and unwatches existing OS watches (`Inner::unwatch_all`) before re-applying them, while
  `Watcher::set_all` keeps its `*old == new` short-circuit.
- `invalidate::activated` separates re-reading excludes (`watch.refresh`, every activation) from rearming OS watches
  (`watch.rearm`, only after a long absence of five minutes or more, when `Which::Old` reloads every repo status).
- Why so: tearing down and recreating a live macOS FSEventStream starts from "now" and drops events written just before
  focus returned. A short absence skips reloading off-screen watched repos and depends on those in-flight events; a long
  absence reloads all statuses anyway, so rearming cannot lose recent edits.
- Rejected: unwatching inside `Watcher::set_all` when `watched == want` (dropping a covered file watch for one remote
  client tore down the shared repo stream and lost in-flight status events for another client); rearming on every short
  activation (dropped edits written right before refocusing).
- Held by: `watch::Watcher::rearm`, `invalidate::activated`, `invalidate::watching::follow`.
- Watched by: `core` `watch::tests::setting_the_same_watches_again_restores_a_dropped_watch` and `kernel`
  `workset::tests::a_short_absence_reads_the_mission_on_screen_and_what_no_watch_sees`.

To look at: A watch dropped by the OS during an absence shorter than five minutes is not rearmed until the next long
absence or watch-set change.

## Environment override reloads ride on settings changes, not the wire

`secrets::overrides_in` had no invalidation triggers and stayed stale for up to 30 seconds after environments changed in
Settings, Repositories or an agent tool.

- Added a local-only `#[serde(skip)] On::Environments` variant, emitted by `settings::extension_changes` whenever
  `envProfiles` or `repoDefaults` changes, and subscribed `secrets::overrides_in` to it.
- Because `extension_changes` runs on both local `settings::refresh` and remote `Settings::project_snapshot`, both local
  and remote views reload at once without adding anything to the 0.11.3 wire protocol.
- Rejected: a serialized `On` variant on the wire (unknown to 0.11.3 peers); manual refresh calls at each env writer
  (easy to miss remote projections or other callers).
- Held by: `settings::extension_changes`, `secrets::overrides_in`.
- Watched by: `kernel` `secrets::tests::overrides_reload_after_env_writes_locally_and_on_a_host`.

To look at: Plugin-written checkout secrets (`secrets::save_checkout`) do not touch `settings.json`, so edits to that
layer while `overrides_in` is already held still rely on the 30-second freshness window.

## Small ones

- `SharingEdit::Revoke` in `crates/kernel/src/calls/dispatch.rs` now calls `invalidate::checks_changed(cx)` instead of
  only invalidating repos in the caller's workspace, so revoking an accepted check from any workspace refreshes open
  mission previews locally and remotely
  (`workset::tests::check_edits_and_revocations_reload_local_and_remote_previews`).
