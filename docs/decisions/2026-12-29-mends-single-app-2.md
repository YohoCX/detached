# App view, tab, relay, Council, update and log mends

2026-12-29.

## Self-check answers stand above findings and in summaries
Self-check over a question showed "Nothing found in this round." and counts, hiding `done(note)`.
- `self-check` renders `done(note)` from `state.cases()` above findings and prints `answer:` lines in summaries.
  Rejected: extending GraphQL `councils`. Rule / Tests: `outcome::has`, `outcome::render`, `live::summary`;
  `a_self_check_shows_its_answer`, `a_self_check_summary_gives_the_answer_instead_of_counts`.
To look at: GraphQL `councils(run:)` still omits `note`, and `live::summary` omits finding counts on `self-check`.

## Removing a remote machine's last or active relay asks first
Turning off `Public relays` on another machine saved immediately and could cut off a relayed host.
- Remote relay edits ask when the new list is empty or drops the active relay (inline banner or dialog warning).
  Local and safe removals save at once. Rejected: confirming every toggle. Rule / Tests: `Network::relay_cutoff`;
  `removing_the_last_relay_of_another_machine_asks_first`, `the_network_page_of_a_machine_changes_that_machine`.
To look at: the guard lives in the Network UI only, and active-relay checks rely on `live_path` / `live_route`.

## Moving a private plugin file or adding a Loose file's repo replaces its tab
Moving an open private plugin file left the tab on the deleted path; `Add <repo>` on a `Loose` file opened a second
tab and dropped unsaved edits, while reload errors hid when unsaved.
- `Tree::move_private` and `OpenFrom::AddedRepo` call `panel::replace_file` (`file_tabs::replace_file`), saving drafts
  via `blocking::save`, removing the old key only when paths differ, rebinding tabs and updating `Workspace::shown`.
  `Loose` shares `content::load_error` / `head::failed` and guards focus via `keys`. Rejected: merging `Loose` and
  `FileView`, or refusing dirty moves. Rule / Tests: `file_tabs::replace_file`, `open::open_in`, `Loose::loaded`,
  `content::load_error`, `Tree::render`; `moving_an_open_private_file_keeps_its_tab_and_mark`,
  `loose_file_add_repo_replaces_tab_with_draft_and_shows_reload_error_without_stealing_focus`.
To look at: clean non-empty files reopen in Read mode on replace, and `replace_file` rebinds the active window only.

## The leader key alone is reserved, and clashes name every command
Recording the lone leader key offered `Use them here` while naming one command and unbinding all leader sequences.
- The lone leader key is refused as reserved; multi-command clashes deduplicate and list every affected command.
  Rejected: subtracting single chords or forbidding custom leader sequences. Rule / Test: `Page::save`, `clashes`;
  `person::keys::reserved_leader_and_multi_command_clashes_are_told_whole`.
To look at: a leader sequence clashing with an existing leader command still unbinds both chords on `Use them here`.

## Plugin themes apply to every workspace and load before the window opens
Workspace-scoped plugin themes never showed in Appearance, and user or plugin themes flashed Graphite at start.
- Theme-only entries (`Manifest::themes_only`) install for every workspace only; `appearance::take` saves `theme.path`
  in `ui.json`, loaded in `appearance::init` before open. Rejected: loading one workspace's themes globally or scanning
  plugins synchronously on startup. Rule / Tests: `Manifest::themes_only`, `Page::offer`, `appearance::start_file`;
  `a_plugin_of_one_workspace_says_its_themes_need_every_workspace`,
  `an_own_or_plugin_theme_holds_from_the_first_look_after_a_restart`.
To look at: catalog publishing must set `themes_only: true`; an offline-removed plugin paints cached `theme.path` once.

## Every added folder without its own group gets a head, and orphan worktrees remove cleanly
Added folders with subfolders lacked a head, and removing a merged worktree whose main repo was outside failed.
- `rows::extra_groups` gives a folder head to every added folder without a group or solo repo (`build_group` hides
  empty rows and chevrons). `calls::git::edit_worktree` allows `WorktreeEdit::Remove` when `path` is listed with
  `worktree_of == repo`. Rejected: folder actions only in Settings, or passing worktree path as `repo`. Rule / Tests:
  `rows::extra_groups`, `build_group`, `calls::git::edit_worktree`;
  `an_added_folder_with_subfolders_is_marked_read_only_and_removed`, `an_orphan_worktree_that_is_merged_is_removed`,
  `an_unlisted_repository_is_refused_except_removing_its_listed_worktree`.
To look at: a single-repo workspace now shows its default folder head; worktree match compares stored path strings.

## Unread chat scroll tracks view visibility instead of a one-second timer
Returning within a second jumped past unread replies; staying visible while preparing or with an expanded terminal
jumped up; and streaming more tokens into an already-started text item jumped to the bottom.
- `ChatDocs::set_visible` forwards `dock::sync_visible` to `ChatView::set_visible`, recording `placed` count and
  trailing `Item::Text` length on leave; `open_at_unread` restores on return, dropping the 1 s heuristic. Rejected:
  keeping a timer. Rule / Tests: `ChatDocs::set_visible`, `ChatView::set_visible`, `ChatView::open_at_unread`;
  `unread_scroll_restore_tracks_visibility_and_streaming_text`,
  `a_chat_opens_at_unread_on_fast_return_and_stays_put_behind_an_expanded_terminal`.
To look at: `Shell::render` defers `set_in_sight`, so returning from Home restores unread scroll on the second frame.

## Returning to a file keeps its place, and Markdown headers follow preview state
Clicking an open file or Back jumped to line 1; Find or Go to Line on Markdown left `Read` selected, and read-only
Markdown had no button back to Preview.
- `FileView::show` keeps place and focuses on the same file without a line; leaving (`show`, `Viewer::show`,
  `ViewerDocs::removed`) calls `nav::remember_line` without overwriting explicit lines. `head::reading` reads
  `preview.is_none()` for Markdown, offers `Read | Source` when read-only, and Find/Go to Line syncs
  `code.set_edit(true)`. Rejected: resetting `Body::Loading` on `!same_file` or changing serialized `Location`.
  Rule / Tests: `Nav::remember_line`, `FileView::show`, `FileView::leaving`, `head::reading`;
  `remember_line_fills_nearest_entry_without_overwriting_an_explicit_line`,
  `reopening_the_open_file_or_going_back_keeps_where_one_was_reading`,
  `markdown_header_tracks_source_after_find_or_goto_and_read_only_markdown_returns_to_preview`.
To look at: switching tabs still shows prior text until read; re-visiting keeps the first remembered line until fresh.

## Job log retries job metadata without changing the wire shape
When `pipeline_jobs` failed, a finished job log dropped `Only failures` and `Open in browser`, and `Only failures`
drew dead section fold arrows.
- `JobLog::fetch` tracks `complete` and routes `pipeline_jobs` failures through the error banner, backoff and
  `Try again`; `JobLog::line` hides chevrons in `only_failures`. Rejected: extending `JobLogChunk`. Rule / Test:
  `JobLog::fetch`, `JobLog::line`; `failed_job_recovers_metadata_after_jobs_failure_and_hides_fold_arrows_in_only_failures`.
To look at: a `Doc::Job` opened with `pipeline: None` still has no `pipeline_jobs` to retry.

## One review act carries verdict, summary, comments and original head
GitHub Request changes and Approve ignored waiting line comments, and an author push disabled Submit review.
- `MrPage::send_review` / `GitHub::submit_review` send `ReviewComments` with `ReviewVerdict` (`serde(default)`),
  summary, comments, original `head_sha` (clear after ok); `a_review_carries_its_verdict_and_comments_after_a_push`.
To look at: `base_sha` mismatches still block (pinned by core test); rejected dropping that; level-3 guards old hosts.

## Host updates cross protocol mismatches and warn before a local restart
Updating this computer across a protocol bump hid `Update` on older machines; non-service hosts showed a red error and
hid their version; disconnect or workspace switch dropped update status; local restarts gave no warning of paired hosts.
- `Call::across_protocols` allows `HostUpdateStatus` and `HostUpdate` across protocols (paired peers, no ticket),
  `HostStatus.service` (`serde(default = true)`) lets non-service hosts report their version without service buttons,
  `Machines` keys `HostUpdates` by `Machine` for `Online` and older `Incompatible` hosts, and `restart_warning`
  (`settings/updates.rs`) names older paired hosts via `Remote::all`. Rejected: opening other calls across protocols or
  adding a `settings -> remote` upward dependency. Rule / Tests: `Call::across_protocols`, `Scope::call_connection`,
  `calls::serve::refused`, `update::host_status`, `Machines::follow_updates`, `settings::updates::restart_warning`;
  `host_updates_work_across_protocols_and_non_service_reports_version`,
  `an_incompatible_older_machine_can_be_updated_and_non_service_shows_its_version`,
  `restarting_for_an_update_names_paired_machines_to_update_first`.
To look at: releases carry no protocol field, so local restart warns whenever an older paired host exists; hosts before
this build still refuse cross-protocol update calls.

## Startup failures alert when there is no terminal
Desktop launches that failed before opening a window wrote only to stderr and exited silently; macOS `on_reopen`
dropped `owner::show` errors.
- `main::fail` and macOS `on_reopen` log to `app_log` and, when `os::should_alert` holds (interactive, stderr not a
  terminal), show a system alert via `os::alert` (`osascript`, `MessageBoxW`, `zenity`, `kdialog`, `notify-send`).
  Rejected: spawning helpers from `app` or alerting in headless/CLI runs. Rule / Tests: `os::alert`, `os::should_alert`,
  `main::fail`; `detached_core::os::alert::tests`.
To look at: Linux without zenity, kdialog or notify-send still falls back to stderr and the log file only.

## One LogList follows growing process and plugin logs
Process logs opened at the oldest line, never followed new output, and hid Copy for 500 or fewer lines.
- `kit::code::LogList` holds scroll-to-end and follow tracking for `Processes` and plugin `LogView` (`job_log` keeps
  its own); `Processes::process_log` shows `Copy log` for any non-empty log and the earlier-lines note only above
  `SHOWN`. Rejected: adding a separate follow toggle to the process log bar. Rule / Tests: `kit::code::LogList`,
  `Processes::sync_log`, `Processes::process_log`; `log_list_starts_at_the_end_follows_growth_and_pauses_on_scroll_up`,
  `a_process_log_opens_at_the_end_and_copies_short_output`.
To look at: `LogList::sync` tracks visible line count, so once capped at 500 lines the sliding window stays pinned.

## Small ones
- `dock::place::widen` guards tight splits and `sizes::menu` clamps; `appearance::reload` checks active theme path.
- `plugins::tab::View::reload` restarts failed TUI tabs; Settings `Reset` resets text size; terminal zoom checks `whole`.
- `ChatView`: `paste` clears selection; `work_key` / `open_resolved_asks` unfold; `standing` orders `paused_council`.
- Council headers/titles cover Issue, Document and Question; `JobDocs::replace` calls `JobLog::reopen`.
- MR/Changes filters stay visible and clear on Escape; `CommitDetails::range` titles ranges; `jql_of` / `JiraView` pager.
- `Page::reset` opens clashing rows inline with `Use them here` (`a_reset_clash_shows_inline_and_reclaims_the_default`).
- `Notice::text` adds `Notice::files` to Copy and App Log (`notice_text_and_log_include_conflicted_files`,
  `what_is_in_the_way_of_a_checkout_is_put_aside`).
- Linux `service::starts_at_login` returns `Ok(None)` when `detached.service` is missing and `set_enabled` enables the
  unit before linger (`boot_setup_enables_the_unit_before_linger_and_hides_missing_units`).
