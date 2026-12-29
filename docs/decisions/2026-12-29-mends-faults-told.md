# Tell the person when work fails, and keep one sync state

2026-12-29, on seven failures that used to disappear or leave stale state: partial mission finishes, missing chat
folders, unopenable past mission chats, unreadable interrupted Council trees, stuck repository sync badges, silent
own-relay refusals, and leftover plugin secrets.

## Archive first when an agent finishes a mission

When removing one worktree failed during a multi-repository agent Finish, the mission stayed open with an earlier
worktree already gone and nothing on screen said why.

- Check preconditions first, archive the mission in its manifest, then remove each planned worktree and collect
  failures in `FinishOutcome::failed` instead of returning early.
- The agent's reply includes `failed` entries with path and reason, and a warning notice tells the person.
- Why: matches the person's Finish sheet so cleanup errors cannot strand an altered mission unarchived or drop its
  history record.
- Rule: `core::sessions::provision::lifecycle::finish_session` and `kernel::finish::finish_session`.
- Tests: `finish_session_archives_first_and_reports_worktrees_that_could_not_be_removed`,
  `person::finish::agent_finish_archives_and_warns_when_a_worktree_cannot_be_removed`.

Rejected: removing worktrees before archiving (leaves partial cleanup unarchived and drops the record); dropping
cleanup errors silently.

To look at: cancelling mid-cleanup after archiving records remaining worktrees in `failed` instead of un-archiving
the mission. The UI test covers local agent Finish; remote delivery relies on the normal host notice path.

## One last sync state on each repository

A red `Diverged` or `fetch failed` badge stayed on a repository row and under Needs a hand even after the branch was
fixed locally or another fetch succeeded.

- Replace `Repo::outcome` and `Repo::auto_fetch_error` with one `Repo::last_sync: Option<SyncError>` (`Diverged`,
  `Failed`, `AutoFetch`), written by `calls::git::sync` (and `Scope::sync` for projected repos) and
  `autofetch::finish`.
- Any successful manual or automatic sync clears `last_sync`; background fetches stay silent. `Repo::set_status`
  clears `Diverged` once `ahead == 0 || behind == 0`.
- Why: one source of truth owned by the kernel sync path, cleared automatically when git status disproves divergence.
- Rule: `kernel::repo::Repo::{set_status, record_sync, record_auto_fetch}`.
- Tests: `a_sync_failure_stays_until_success_or_status_clears_it`,
  `manual_sync_and_auto_fetch_share_last_sync_and_status_clears_divergence`,
  `person::repos::a_failed_sync_clears_once_mended`.

Rejected: keeping two fields and cross-clearing them; preserving the 5-second success fade on `Repo::outcome` (no
view displayed successful outcomes).

To look at: a successful background auto-fetch clears `SyncError::Diverged` too, falling back to live ahead/behind
counts on the row. Background auto-fetch errors on a remote host are still not streamed over the projection; only
client-initiated syncs update projected `last_sync`.

## Show own-relay sync refusals and back off

An own relay rejecting device-list updates with HTTP 403 or 409 looked healthy and fast in Settings > Network while
blocking new devices and retrying every 3 seconds.

- `detached_remote::relay::sync` records each own relay's last `RelaySync` (`Ok`, `UnknownHost`, `Conflict`,
  `Failed`) in a watch channel and waits 60 seconds after 403 or 409 instead of retrying from 3 seconds.
- `NetEndpoint` adds optional `relay_errors` (`serde(default, skip_serializing_if)` so 0.11.3 stays compatible).
  Settings > Network shows the error on the relay's row in red (`It does not know this computer any more, add it
  again` for 403); Check now shows `{ms} ms · {error}` in red and excludes refusing relays from "the fastest".
- Why: latency measures reachability, not admission; keeping sync state on `Link` feeds local and remote views
  without extra polling or wire calls.
- Rule: `detached_remote::relay::{sync, next_sync_delay}`, `app::remote::network::check::speeds_with`.
- Tests: `sync_backoff_doubles_to_cap_and_resets_on_success`,
  `own_relay_records_403_and_409_and_clears_once_accepted`,
  `a_refusing_own_relay_shows_its_error_and_is_not_fastest`,
  `person::machines::an_own_relay_that_refuses_shows_why_in_settings`.

Rejected: probing admission inside Check now (still silent until checked manually); stopping retries forever after
403/409 (a recovered or re-enrolled relay should clear on its own).

To look at: on a remote machine's Network page, `relay_errors` is loaded on open, reconnect, settings change, and
Check now rather than pushed live, so a refusal starting while the page is open appears on Check now or reopen.

## Delete secrets before removing a plugin or workspace

Removing a plugin ignored errors from `secrets::remove_plugin` at the end, leaving old tokens in the credential store
even though removal said secrets were deleted too.

- `core::plugins::remove` checks that the plugin directory exists, deletes its scoped secrets first for valid plugin
  ids, and stops with that error before stopping processes or deleting files.
- `AppState::remove_workspace` calls `secrets::remove_workspace` (`ws:`, `own:`, `plugin:ws:`) before editing
  `settings.json` (`removing_a_workspace_fails_and_keeps_it_when_its_secrets_cannot_be_deleted`).
- Why: keeps plugin and secrets consistent so a failed secret delete leaves the plugin visible to retry once the
  store is unlocked.
- Rule: `core::plugins::remove`, `core::settings::AppState::remove_workspace`.
- Test: `core::plugins::tests::remove_stops_when_secrets_cannot_be_deleted`.

Rejected: removing the plugin first and returning a partial-failure warning (orphans secrets with no installed plugin
left to retry from).

To look at: neither can be removed while the store is locked; invalid plugin ids skip secret deletion.
`repo_defaults::edit_exception` still edits settings before `secrets::prune`, though it returns the error.

## Report errors when opening a mission's past chat

Opening a mission on another machine whose past conversation belonged to a disabled agent or unavailable transcript
silently opened a blank chat, letting the next message start a second conversation.

- `calls::chat::open` awaits `chat::when_indexed`, `own()` returns the mission's past conversation without filtering
  by `config.shows`, and `find` falls back to `OpenChat::New` only when no past conversation exists.
- Why: matches Resume and local open behavior so disabled-agent and missing-transcript errors reach the person
  instead of creating a duplicate chat.
- Rule: `kernel::calls::chat::open::{open, own}`.
- Test: `opening_a_mission_chat_does_not_fall_back_to_a_blank_chat_when_its_past_chat_cannot_open`.

Rejected: keeping the `config.shows` filter or mapping `find` errors to a new chat (both conflate failure with none).

To look at: if an indexed transcript file is removed outside the app, opening that mission now returns "The
conversation is no longer available" instead of silently starting a fresh chat.

## Report failed task stops as chat notes

- Refused task stops were silent; `claude::Client::stop` (when not closing, beside `lost`) and `codex::session::Live`
  (`Request::Terminate`) emit `Update::Note("Could not stop the background command: …")`. Rejected `Update::Refused`
  (says kept setting and sets `Session::refused`). Tests: `a_refused_stop_task_is_a_note_and_the_session_goes_on`,
  `a_refused_stop_task_reports_a_note_and_only_unsupported_drops_the_piece`.
To look at: `claude::Client::stop` also runs on turn cancel, so cancel-time stop refusals post a note as in Codex.

## Word forbidden workers per audience and link the setting

- `WorkLimit::None` showed agent wording and left `Start now` dead. `work::policy` returns `Err(Stuck::Forbidden)`
  (`to_agent`/`to_person`); `mission::tasks` observes settings, greys `Start now`, offers `Limits and prices`
  (rejected bypass or 1-click toggle: 3 choices; `forbidden_workers_speak_to_the_person_and_offer_the_setting`).
To look at: turning `None` off updates the row at once; the task runs on `Start now` or the 20s `plan` pass.

## Small ones

- Refuse unarchiving a chat whose folder is gone: `kernel::calls::chat::history::history_edit` checks
  `Path::new(&repo).is_dir()` when `archived == Some(false)` and refuses instead of writing and immediately
  re-archiving (`unarchiving_a_chat_whose_folder_is_gone_is_refused`).
- Record unreadable finder trees when closing an interrupted Council: `core::council::tree::finish_finder` is shared
  between `run::teardown` and `kernel::council::live::ops::close_locked` so `tree::finish` errors record
  `Event::Kept` before `RunEnded(Interrupted)` (`closing_an_interrupted_run_records_an_unreadable_finder_tree_as_kept`).
- Usage `MachineNote::Missing` carries the error; "could not be reached" is only for `Error::Link` or a disconnected
  host (`usage/{view,chart}.rs`; `a_local_usage_error_says_why_instead_of_unreachable`).
- Incompatible hosts retry every 10m (`client::wait_retry`, `an_incompatible_host_is_tried_again_after_ten_minutes`)
  and from Places (`places::open_target`, `a_workspace_of_an_incompatible_machine_opens_once_it_is_updated`).
- Add repositories hides stale repos while `!is_read(cx)` and greys Add with "Look in this folder first"
  (`repos/list/add.rs`; `editing_the_folder_in_add_hides_stale_repositories`).
To look at: Places host `Open` buttons (`places/rows.rs`) still open the machine page without calling `retry()`.
