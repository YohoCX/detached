# Wait until state is known before acting or showing empty copy

2026-12-29

## Empty copy only when a load succeeded

When a load failed with no cached value, Council task, Installed plugins, and Ports showed contradictory empty copy
beneath the error banner. At startup with a plugin theme chosen, an unread plugin list was treated as empty and posted
a red error notice that stayed after the theme loaded.

- Empty states now render only on `Known::Is`; `Known::Failed` leaves the error banner alone with a `Try again` button.
- `appearance::reload` reads `active.plugins.known(cx)` and keeps a missing theme pending while `Known::Reading`,
  storing `plugins_reading` in `Seen` so the reload after plugins finish is not skipped. Loading a theme dismisses any
  prior theme error notice.
- Rejected: checking `loading()` alone (which collapses failed loads into empty states) or hiding the error banner.
- Held by: `TaskView::render`, `Page::installed`, `Ports::list`, `appearance::reload`, and `appearance::take`.
- Watched by: `notices::a_failed_load_shows_no_empty_state_beneath_its_error` and
  `appearance::tests::plugin_theme_waits_for_plugins_and_dismisses_notice_when_loaded`.

## Keep the chosen theme's path across restarts

After a restart, a broken user theme file whose filename stem did not match its JSON `name` was reported as missing
instead of naming the file and its parse fault.

- Persist the loaded theme's file path under `theme.path` in `ui.json` (absent in older data, so backward compatible)
  and pass it as `last` to `files::find` on startup; clear `active.path` when switching to another theme name.
- Rejected: reporting every broken file in `themes/` when `last` is `None`, which contradicts the existing `files::find`
  test expecting unrelated broken files to stay ignored without a previous path.
- Held by: `appearance::init`, `appearance::take`, and `appearance::choose`.
- Watched by: `looks::a_broken_own_theme_tells_its_fault_after_a_restart` and
  `appearance::files::tests::a_theme_that_cannot_be_had_says_why`.
- To look at: if someone writes a broken theme file and edits `ui.json` by hand without loading it once, `theme.path` is
  not set and `files::find` still only matches by filename stem.

## Show bound forwards while a machine is offline

When a remote host disconnected, Ports returned early with only the offline note, hiding active local forwards while
keyboard shortcuts still acted on hidden entries.

- `Ports::lines` is the single list for rendering and keys: while `away(cx)` is `Some`, it includes only bound forwards
  and omits cached remote ports. `Ports::list` draws them under the offline note (keeping the note alone when none are
  bound) and disables local-port editing while offline.
- Rejected: keeping forwards hidden and blocking keys while offline, which leaves bound local listeners uninspectable
  and unstoppable until reconnect.
- Held by: `Ports::lines` and `Ports::list`.
- Watched by: `ports::forwarded_ports_stay_visible_and_stoppable_while_a_machine_is_away` and
  `ports::a_program_of_a_machine_is_opened_through_a_port_here`.

## Startup actions wait for settings and the chat index

Startup task recovery raced with settings loading and could launch workers against default limits or broken settings.
Mission deletion read an unread in-memory chat index, orphaning transcripts on disk, and failed permanently if an owned
transcript file was already missing.

- Add `Settings::when_ready` (shared by `remote::host::subscribe` and `session::plan::recover`) and skip auto-starting
  saved tasks when `work::settings_broken` holds (corrupt file or invalid adapters/council block), keeping saved tasks
  intact in their list.
- In `delete_sessions`, await `chat::when_indexed` before `chat::owned_by`, and let `when_indexed` resolve after an
  index error instead of hanging forever. Treat a missing transcript file as already deleted while preserving real
  removal or directory-read errors.
- Rejected: bypassing `Index` to re-read disk directly inside `delete_sessions`, or letting missing files block mission
  deletion permanently.
- Held by: `Settings::when_ready`, `work::settings_broken`, `session::plan::recover`, `chat::when_indexed`,
  `delete_sessions`, and the transcript delete helpers.
- Watched by: `session::plan::tests::recover_waits_for_settings_and_skips_broken_settings`,
  `calls::worksets::tests::deleting_a_mission_waits_for_the_chat_index_and_handles_missing_transcripts`, and
  `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path`.
- To look at: `delete_removes_the_transcript_and_its_folder_and_never_follows_a_path` previously asserted that deleting
  an already-removed transcript returns `Err`; that line now asserts `Ok(())` so missing transcripts count as deleted.

## Surface refresh and identity failures on Issues and model prices

When loading trackers failed, Issues showed the setup screen; refresh failures over cached lists, details, and boards
vanished silently; and a failed user check let `Only mine` empty the board. On Limits and prices, a failed model load
still claimed the list was not read yet.

- `JiraView::render`, `render_list`, `IssueView::body`, `render_board`, and `prices_table` now branch on `Known`: a
  failed initial load shows the error with `Try again` (or an error line for model prices), while a refresh failure
  over cached data renders a quiet error line above the kept content. `JiraRead::Sources` checks `plugins::list` when
  no trackers were found so plugin scan errors surface instead of the setup screen.
- `jira::verified_user` returns `Result<String>` without caching failures, `JiraBoards` carries `me_error` alongside
  `me` (`#[serde(default)]` for 0.11.3 compatibility), and `Only mine` stays off and greyed with the reason without
  hiding cards in `matches_filters`.
- Rejected: discarding cached issues on a refresh failure, or caching a failed user lookup for five minutes.
- Held by: `JiraView::render`, `JiraView::render_list`, `IssueView::body`, `JiraView::render_board`,
  `JiraView::current_user_reason`, `jira::verified_user`, `JiraRead::Sources`, `JiraRead::Boards`, and `prices_table`.
- Watched by: `issues::issues_show_load_error_instead_of_setup_when_trackers_fail`,
  `issues::issues_keep_cached_data_on_refresh_errors_and_disable_only_mine_without_user`,
  `jira::tests::verified_user_returns_error_without_caching_failure`, and
  `usage::a_failed_models_load_says_so_instead_of_not_read_yet`.
- To look at: when a Jira account exists and reading plugins fails, `JiraRead::Sources` still returns that account;
  `Only mine` still matches assignees by display name.

## Wait for known machine listings and device status

Machines said `Nothing on it yet` while an online host's listing was unread, counted only one workspace per machine,
and counted archived missions. Network settings showed remote access as `Off` with a live switch while device status
was loading or unreadable.

- `work_on` aggregates all loaded workspaces on the machine via `View::scopes_on`, counts only `visible()` missions and
  deduplicated main repositories, and says `Reading what is on it…` while the host answers and none is loaded yet.
  `Machines` and `ConnectSheet` observe listing changes so the line updates as soon as listings arrive.
- `Network::access` disables the switch whenever `devices` is `None`, showing `Reading…` while loading and
  `Could not be read` after a failure or disconnect.
- Rejected: fetching unopened remote workspaces eagerly just to display counts on the Machines page.
- Held by: `machines::work_on`, `View::scopes_on`, `ConnectSheet::new`, and `Network::access`.
- Watched by: `machines::machines_waits_for_listing_sums_workspaces_and_skips_archived_missions` and
  `machines::network_settings_holds_access_toggle_while_devices_are_unknown`.
- To look at: workspaces on a remote machine that have not been opened on this computer are not counted in `work_on`.

## Guard environments, Home feeds, and remote checks

Broken env blocks offered `New`; Home hid review errors and extra trackers; offline checks fell through to local `Good`.
- `Place::unreadable` blocks writes over broken env blocks; `env::Page` shows `Reading…` or error + `Try again`
  (`reload_from_disk`), offering `New` only once read; `PluginFile::head_controls` puts env errors in its tip.
- `today::issues::Issues` queries every tracker (grouped when >1) with errors and `Try again`; `reviews::section_of`
  adds one dim error row (unconfigured stay silent); `check::verdict` says `Not connected` offline and `Check::net`
  scopes latencies. Rejected: overwriting broken blocks or falling back to local UDP/latencies or the first tracker.
- Held by: `Place::unreadable`, `env::Page::loaded`, `today::issues::Issues`, `reviews::section_of`, `check::verdict`.
- Watched by: `settings::environments_page_waits_for_settings_and_blocks_new_on_invalid_block`, `plugin/tests.rs`,
  `issues::home_from_an_issue_groups_every_tracker_and_shows_errors_with_retry`,
  `requests::home_shows_failed_review_fetches_with_retry_and_keeps_unconfigured_repos_silent`, and
  `machines::remote_network_check_reports_not_connected_and_keeps_remote_latencies`.
- To look at: `Try again` on Environments reloads local `settings.json`; remote hosts recover on snapshot/reconnect.

## Small ones

- Refuse closing a mission's sole chat tab in `DocTab::closable` via `dock::chats::only_chat` (leaving second chats and
  main-session chats closable), and show `New chat` in `shell/mission.rs` once the chat index is read and the mission
  has none; watched by `chats::a_mission_s_only_chat_does_not_close_with_the_tab_key`.
- After dropping unsaved text on a missing file, `FileView::loaded` and `Loose::loaded` leave `Code` and show the
  missing-file placeholder; reading a directory yields `Content::Folder` so Markdown links to folders report a folder
  instead of missing (`edits::dropping_unsaved_text_on_a_deleted_file_shows_it_is_gone`,
  `files::a_markdown_link_to_a_folder_says_it_is_a_folder`,
  `git::diff::tests::folders_read_as_folder_instead_of_missing`).
- Drop `!rows.loading()` from `plugins::tab::View::selected` and delete `selected_for_display` so row actions, Copy,
  and Enter stay live during polling refreshes (`plugins::a_polling_plugin_table_keeps_row_actions_live_during_refresh`).
- Reading/error states replace empty copy in `Find`, `Palette`, `Worktrees` (+Enter), `Agents` details, `LogView`,
  `BranchesTab` (cached filter after refresh error), and `repo_settings`; loading repos stay on Home (`Reading…`) and
  read-only repos offer no Commit/Push/Pull; `api::find_repos` checks `metadata`/`read_dir` on the chosen folder.
