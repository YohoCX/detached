# Wait until state is known before acting or showing empty copy

2026-12-29

## Empty copy only when a load succeeded

When a load failed with no cached value, Council task, Installed plugins, and Ports showed contradictory empty copy
beneath the error banner. At startup with a plugin theme chosen, an unread plugin list posted a red error notice.
- Render empty states only on `Known::Is`; `Known::Failed` leaves the error banner with `Try again`.
- `appearance::reload` reads `active.plugins.known(cx)`, keeps a missing theme pending on `Known::Reading` via
  `plugins_reading` in `Seen`, and dismisses prior theme errors once loaded. Rejected: checking `loading()` alone.
- Held by: `TaskView::render`, `Page::installed`, `Ports::list`, `appearance::reload`, `appearance::take`.
- Watched by: `notices::a_failed_load_shows_no_empty_state_beneath_its_error`,
  `appearance::tests::plugin_theme_waits_for_plugins_and_dismisses_notice_when_loaded`.

## Keep the chosen theme's path across restarts

After a restart, a broken user theme whose filename stem did not match its JSON `name` was reported as missing.
- Persist the loaded theme path under `theme.path` in `ui.json` (absent in older data), pass it as `last` to
  `files::find`, and clear `active.path` when switching themes. Rejected: reporting every broken file without `last`.
- Held by: `appearance::init`, `appearance::take`, `appearance::choose`.
- Watched by: `looks::a_broken_own_theme_tells_its_fault_after_a_restart`,
  `appearance::files::tests::a_theme_that_cannot_be_had_says_why`.
- To look at: a broken theme edited by hand into `ui.json` without loading once still matches only by filename stem.

## Show bound forwards while a machine is offline

When a remote host disconnected, Ports returned only the offline note, hiding active local forwards while keys still
acted on them.
- `Ports::lines` is the single list for rendering and keys: while `away(cx)` is `Some`, it includes only bound forwards
  and omits cached remote ports. `Ports::list` draws them under the offline note and disables local-port editing.
  Rejected: hiding forwards and blocking keys while offline.
- Held by: `Ports::lines`, `Ports::list`.
- Watched by: `ports::forwarded_ports_stay_visible_and_stoppable_while_a_machine_is_away`,
  `ports::a_program_of_a_machine_is_opened_through_a_port_here`.

## Startup actions wait for settings and the chat index

Startup task recovery raced with settings loading; mission deletion read an unread chat index, orphaning transcripts,
and failed permanently if an owned transcript was already gone.
- Add `Settings::when_ready` (shared by `remote::host::subscribe` and `session::plan::recover`) and skip auto-starting
  saved tasks when `work::settings_broken` holds, keeping them in their list.
- In `delete_sessions`, await `chat::when_indexed` (which resolves after errors too) before `chat::owned_by`; treat
  missing transcripts as deleted while keeping real removal or read errors. Rejected: bypassing `Index`.
- Held by: `Settings::when_ready`, `work::settings_broken`, `session::plan::recover`, `chat::when_indexed`,
  `delete_sessions`, transcript delete helpers.
- Watched by: `session::plan::tests::recover_waits_for_settings_and_skips_broken_settings`,
  `calls::worksets::tests::deleting_a_mission_waits_for_the_chat_index_and_handles_missing_transcripts`,
  `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path`.
- To look at: `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path` now asserts `Ok(())` for an
  already-missing transcript.

## Surface refresh, identity, and transition failures on Issues and model prices

When loading trackers failed, Issues showed setup; refresh errors vanished silently; a failed user check let `Only
mine` empty the board; failed transition lookups looked like no available transitions; model prices stayed unread.
- `JiraView::render`, `render_list`, `IssueView::body`, `render_board`, and `prices_table` branch on `Known`: failed
  initial loads show error + `Try again` (or an error line), while refresh errors show above kept data.
  `JiraRead::Sources` checks `plugins::list` when no trackers were found.
- `jira::verified_user` returns `Result<String>` without caching failures; `JiraBoards` carries `me_error` (`serde`
  default); `Only mine` stays off and greyed with the reason in `matches_filters`.
- `IssueDetail` carries `transitions_error: Option<String>` (`serde(default, skip_serializing_if)` so 0.11.3 stays
  compatible); `JiraTracker::issue` keeps the issue readable while storing transition failures, `TrackerProvider::
  transitions`, `prepare_act`, and `TrackerIssue.transitions` pass the error on, and detail/chip/MR form surface it.
  Rejected: failing the whole issue read when transitions fail, caching failed lookups, or discarding cached data.
- Held by: `JiraView`, `IssueView::body`, `jira::verified_user`, `JiraRead::Sources`, `JiraRead::Boards`,
  `prices_table`, `JiraTracker::issue`, `TrackerProvider::transitions`, `prepare_act`, `tracker_issue_row`.
- Watched by: `issues::issues_show_load_error_instead_of_setup_when_trackers_fail`,
  `issues::issues_keep_cached_data_on_refresh_errors_and_disable_only_mine_without_user`,
  `issues::a_failed_transition_lookup_shows_its_error_instead_of_none_available`,
  `jira::tests::verified_user_returns_error_without_caching_failure`,
  `jira::tests::failed_transitions_keep_the_issue_and_surface_the_error`,
  `host::tests::trackers::failed_transitions_surface_in_host_read_and_transition_act`,
  `usage::a_failed_models_load_says_so_instead_of_not_read_yet`.
- To look at: when a Jira account exists and plugins fail to read, `JiraRead::Sources` still returns that account;
  `Only mine` matches assignees by display name; an HTTP 200 with zero transitions still hides move actions.

## Wait for known machine listings and device status

Machines said `Nothing on it yet` while an online host's listing was unread, counted only one workspace, and counted
archived missions. Network settings showed remote access as `Off` with a live switch while device status was unknown.
- `work_on` aggregates loaded workspaces via `View::scopes_on`, counts `visible()` missions and deduplicated main repos,
  and says `Reading what is on it…` while unread. `Machines` and `ConnectSheet` observe listing changes.
- `Network::access` disables the switch whenever `devices` is `None` (`Reading…` or `Could not be read`).
  Rejected: fetching unopened remote workspaces eagerly.
- Held by: `machines::work_on`, `View::scopes_on`, `ConnectSheet::new`, `Network::access`.
- Watched by: `machines::machines_waits_for_listing_sums_workspaces_and_skips_archived_missions`,
  `machines::network_settings_holds_access_toggle_while_devices_are_unknown`.
- To look at: unopened remote workspaces are not counted in `work_on`.

## Guard environments, Home feeds, checks, and docs index

Broken env blocks offered `New`; repo check exceptions showed the workspace default while definitions were unread or
failed; an unreadable `docs/INDEX.md` was told as missing; Home hid review errors, extra trackers, and preview errors.
- `Place::unreadable` blocks writes over broken env blocks; `env::Page` shows `Reading…` or error + `Try again`
  (`reload_from_disk`), offering `New` only once read; `PluginFile::head_controls` puts env errors in its tip.
- `Check::render` checks `defs.read(cx).known()`, showing `Reading…` or error + `Try again` and offering `Change` only
  once read. `Docs::read` keeps an existing unreadable or linked `docs/INDEX.md` in `all` with its error (`index =
  true`) so `DocsApp` never offers `Create index…`, and `Ctx::docs` returns that error when no plans/decisions exist.
- `today::issues::Issues` queries every tracker with errors and `Try again`; `reviews::section_of` adds one dim error
  row; `today::ready::how` takes `Known` (`its branches could not be read` on error, `merged` when none remain);
  `check::verdict` says `Not connected` offline and `Check::net` scopes latencies.
  Rejected: overwriting broken blocks, falling back to defaults/local latencies, or treating unreadable indexes absent.
- Held by: `Place::unreadable`, `env::Page::loaded`, `Check::render`, `Docs::read`, `Ctx::docs`, `today::issues`,
  `reviews::section_of`, `today::ready::how`, `Today::merge`, `check::verdict`.
- Watched by: `settings::environments_page_waits_for_settings_and_blocks_new_on_invalid_block`,
  `settings::repository_check_waits_for_its_definitions_and_retries_errors`, `plugin/tests.rs`,
  `docs::tests::unreadable_index_is_kept_as_an_error_instead_of_missing`,
  `knowledge::an_unreadable_index_is_shown_as_unreadable_not_missing`,
  `issues::home_from_an_issue_groups_every_tracker_and_shows_errors_with_retry`,
  `requests::home_shows_failed_review_fetches_with_retry_and_keeps_unconfigured_repos_silent`,
  `today::ready::tests::ready_summary_distinguishes_reading_failed_merged_and_passed`,
  `home::ready_to_ship_reports_preview_errors_instead_of_looking_forever`,
  `machines::remote_network_check_reports_not_connected_and_keeps_remote_latencies`.
- To look at: `Try again` on Environments reloads local `settings.json`; a failed `git log` in `Docs::load` is still
  treated as not stale.

## Small ones

- Refuse closing a mission's sole chat tab (`DocTab::closable`, `dock::chats::only_chat`) and show `New chat` in
  `shell/mission.rs` once indexed (`chats::a_mission_s_only_chat_does_not_close_with_the_tab_key`).
- Dropped unsaved text on a missing file shows the missing placeholder; directories read as `Content::Folder`
  (`edits::dropping_unsaved_text_on_a_deleted_file_shows_it_is_gone`,
  `files::a_markdown_link_to_a_folder_says_it_is_a_folder`,
  `git::diff::tests::folders_read_as_folder_instead_of_missing`).
- Drop `!rows.loading()` from `plugins::tab::View::selected` so row actions stay live during polls
  (`plugins::a_polling_plugin_table_keeps_row_actions_live_during_refresh`).
- `Palette::load_branches` streams repositories via `FuturesUnordered` (keeping `picked` by identity) and adds dim
  `Branches of <repo> could not be read` rows on error
  (`search::a_failed_repo_reports_its_branches_while_other_repos_show`).
- `ext_doc::View` keeps `scope` and `id` and wires `Try again` on its error banner
  (`plugins::a_failed_external_doc_loads_when_tried_again`).
- Reading/error states replace empty copy in `Find`, `Palette`, `Worktrees`, `Agents`, `LogView`, `BranchesTab`, and
  `repo_settings`; loading repos stay on Home (`Reading…`), read-only repos offer no Commit/Push/Pull, and
  `api::find_repos` checks `metadata`/`read_dir`.
- Keep `Log` on broken plugins (`installed::Page::acts`, `plugins::a_broken_plugin_still_opens_its_log`).
- Keep cached plugin rows and selection under a `Try again` banner on failed polls (`plugins::tab::View`, `rows.rs`;
  `plugins::a_failed_poll_keeps_a_plugin_table_visible`).
- Show `No branch` in `Repository::head` only when read (`repos::repository_page_shows_no_branch_only_when_detached`).
- Keep cached Council entries on refresh error in `Waiting` (`waiting::tests::failed_rounds_refresh_keeps_waiting`).
