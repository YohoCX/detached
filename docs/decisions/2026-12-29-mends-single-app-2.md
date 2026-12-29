# App view, tab, relay, Council, update, sync, plugin and log mends

2026-12-29.
## Self-check answers stand above findings and in summaries
Self-check over a question showed "Nothing found in this round." and counts, hiding `done(note)`.
- `self-check` renders `done(note)` from `state.cases()` above findings and prints `answer:` in summaries.
  Rejected: extending GraphQL `councils`. Rule / Tests: `outcome::has`, `outcome::render`, `live::summary`;
  `a_self_check_shows_its_answer`, `a_self_check_summary_gives_the_answer_instead_of_counts`.
To look at: GraphQL `councils(run:)` omits `note`, and `live::summary` omits finding counts on `self-check`.
## Removing a remote machine's last or active relay asks first
Turning off `Public relays` on another machine saved immediately and could cut off a relayed host.
- Remote relay edits ask when empty or dropping the active relay (banner/dialog); local/safe edits save at once.
  Rejected: confirming every toggle. Rule / Tests: `Network::relay_cutoff`;
  `removing_the_last_relay_of_another_machine_asks_first`, `the_network_page_of_a_machine_changes_that_machine`.
To look at: the guard lives in Network UI only, and active-relay checks rely on `live_path` / `live_route`.
## Moving a private plugin file or adding a Loose file's repo replaces its tab
Moving a private file left its tab on the old path; `Add <repo>` opened a second tab, dropped edits, hid reload errors.
- `Tree::move_private` and `OpenFrom::AddedRepo` call `panel::replace_file` (`file_tabs::replace_file`), saving via
  `blocking::save`, dropping the old key, rebinding tabs/`Workspace::shown`. `Loose` shares `load_error`/`head::failed`
  and guards focus via `keys`. Rejected: merging `Loose`/`FileView` or refusing dirty moves. Rule: `replace_file`,
  `open::open_in`, `Loose::loaded`, `Tree::render`; `moving_an_open_private_file_keeps_its_tab_and_mark`,
  `loose_file_add_repo_replaces_tab_with_draft_and_shows_reload_error_without_stealing_focus`.
To look at: clean non-empty files reopen in Read mode on replace, and `replace_file` rebinds the active window only.
## The leader key alone is reserved, and clashes name every command
Recording the lone leader key offered `Use them here` while naming one command and unbinding all leader sequences.
- Lone leader key is refused; multi-command clashes deduplicate and list every command. Rejected: subtracting chords or
  forbidding custom leaders. Rule: `Page::save`, `clashes`; `reserved_leader_and_multi_command_clashes_are_told_whole`.
To look at: a leader sequence clashing with an existing leader command still unbinds both chords on `Use them here`.
## Plugin themes apply to every workspace and load before the window opens
Workspace-scoped plugin themes never showed in Appearance, and user or plugin themes flashed Graphite at start.
- `Manifest::themes_only` installs for every workspace only; `appearance::take` saves `theme.path` in `ui.json`, loaded
  in `appearance::init`. Rejected: global workspace themes or sync startup scans. Rule / Tests: `Manifest::themes_only`,
  `Page::offer`, `appearance::start_file`; `a_plugin_of_one_workspace_says_its_themes_need_every_workspace`,
  `an_own_or_plugin_theme_holds_from_the_first_look_after_a_restart`.
To look at: catalog publishing must set `themes_only: true`; an offline-removed plugin paints cached `theme.path` once.
## Every added folder without its own group gets a head, and orphan worktrees remove cleanly
Added folders with subfolders lacked a head, and removing a merged worktree whose main repo was outside failed.
- `rows::extra_groups` gives each added folder without a group or solo repo a head; `calls::git::edit_worktree` allows
  `WorktreeEdit::Remove` when `path` is listed with `worktree_of == repo`. Rejected: folder actions in Settings, or
  worktree as `repo`. Rule / Tests: `rows::extra_groups`, `build_group`, `calls::git::edit_worktree`;
  `an_added_folder_with_subfolders_is_marked_read_only_and_removed`, `an_orphan_worktree_that_is_merged_is_removed`,
  `an_unlisted_repository_is_refused_except_removing_its_listed_worktree`.
To look at: a single-repo workspace now shows its default folder head; worktree match compares stored path strings.
## Unread chat scroll tracks view visibility instead of a one-second timer
Returning within a second jumped past unread replies; preparing, expanded terminals or streaming text jumped.
- `ChatDocs::set_visible` forwards `dock::sync_visible` to `ChatView::set_visible`, saving `placed` count and
  trailing `Item::Text` length on leave; `open_at_unread` restores on return. Rejected: timer. Rule: `set_visible`,
  `open_at_unread`; `unread_scroll_restore_tracks_visibility_and_streaming_text`,
  `a_chat_opens_at_unread_on_fast_return_and_stays_put_behind_an_expanded_terminal`.
To look at: `Shell::render` defers `set_in_sight`, so returning from Home restores unread scroll on the second frame.
## Returning to a file keeps its place, and Markdown headers follow preview state
Clicking an open file or Back jumped to line 1; Find/Go to Line left `Read` selected; read-only Markdown lacked Preview.
- `FileView::show` keeps place/focus on same file without a line; `leaving` calls `nav::remember_line` without
  overwriting explicit lines. `head::reading` checks `preview.is_none()`, offers `Read | Source` read-only; Find/Go to
  Line calls `code.set_edit(true)`. Rejected: `Body::Loading`/`Location` change. Rule: `remember_line`, `show`,
  `head::reading`; `remember_line_fills_nearest_entry_without_overwriting_an_explicit_line`,
  `reopening_the_open_file_or_going_back_keeps_where_one_was_reading`,
  `markdown_header_tracks_source_after_find_or_goto_and_read_only_markdown_returns_to_preview`.
To look at: switching tabs still shows prior text until read; re-visiting keeps the first remembered line until fresh.
## Job log retries job metadata without changing the wire shape
When `pipeline_jobs` failed, a finished job log dropped `Only failures`/`Open in browser`, and drew dead fold arrows.
- `JobLog::fetch` tracks `complete` and routes `pipeline_jobs` errors through banner, backoff and `Try again`;
  `JobLog::line` hides chevrons in `only_failures`. Rejected: extending `JobLogChunk`. Rule / Test: `JobLog::fetch`,
  `JobLog::line`; `failed_job_recovers_metadata_after_jobs_failure_and_hides_fold_arrows_in_only_failures`.
To look at: a `Doc::Job` opened with `pipeline: None` still has no `pipeline_jobs` to retry.
## One review act carries verdict, summary, comments and original head
GitHub Request changes and Approve ignored waiting line comments, and an author push disabled Submit review.
- `MrPage::send_review` / `GitHub::submit_review` send `ReviewComments` with `ReviewVerdict` (`serde(default)`),
  summary, comments, original `head_sha` (clear after ok); `a_review_carries_its_verdict_and_comments_after_a_push`.
To look at: `base_sha` mismatches still block (pinned by core test); rejected dropping that; level-3 guards old hosts.
## Host updates cross protocol mismatches and warn before a local restart
Cross-protocol updates hid `Update` on older hosts; non-service hosts hid version; restarts missed older paired hosts.
- `Call::across_protocols` allows `HostUpdateStatus`/`HostUpdate` (paired, no ticket), `HostStatus.service`
  (`serde(default = true)`) shows version, `Machines` keys `HostUpdates` by `Machine`, `restart_warning` checks
  `Remote::all`. Rejected: more calls or `settings->remote`. Rule: `across_protocols`, `host_status`, `follow_updates`,
  `restart_warning`; `host_updates_work_across_protocols_and_non_service_reports_version`,
  `an_incompatible_older_machine_can_be_updated_and_non_service_shows_its_version`,
  `restarting_for_an_update_names_paired_machines_to_update_first`.
To look at: releases lack a protocol field, so restart warns for any older paired host; old hosts refuse the calls.
## Startup failures alert when there is no terminal
Desktop launches failing before a window exited silently; macOS `on_reopen` dropped `owner::show` errors.
- `main::fail` and `on_reopen` log to `app_log` and call `os::alert` when `os::should_alert` holds (interactive,
  non-tty stderr). Rejected: helpers in `app` or headless alerts. Rule / Tests: `os::alert`, `main::fail`; `os::alert`.
To look at: Linux without zenity, kdialog or notify-send still falls back to stderr and the log file only.
## One LogList follows growing process and plugin logs
Process logs opened at the oldest line, never followed new output, and hid Copy for 500 or fewer lines.
- `kit::code::LogList` handles scroll-to-end/follow for `Processes` and plugin `LogView` (`job_log` keeps its own);
  `Processes::process_log` shows `Copy log` when non-empty and cap note above `SHOWN`. Rejected: follow toggle.
  Rule: `LogList`, `sync_log`, `process_log`; `log_list_starts_at_the_end_follows_growth_and_pauses_on_scroll_up`,
  `a_process_log_opens_at_the_end_and_copies_short_output`.
To look at: `LogList::sync` tracks visible line count, so once capped at 500 lines the sliding window stays pinned.
## Stopping one row of a bulk sync stops the whole batch
Stop during Fetch or Prune over many repos stopped one repo and started the next.
- `Bulk` holds one `Cancel`, repos and stopped op ids; `prune_repos_in` shares `sync_repos_in` (`Kind::Prune`). `Jobs`
  calls `repos::stop_sync`, cancelling active and late ops via `Activity`. Rejected: Fetch only. Rule: `stop_sync`,
  `sync_all`; `cancelling_sync_all_starts_no_further_repos`, `stopping_a_bulk_fetch_or_prune_stops_the_whole_batch`.
To look at: `stop_sync` matches `(scope, label, repo)`; `prune_repos_in` now disables Fetch/Pull while pruning.
## Broken catalog plugins offer Install again and keep their secrets
A broken catalog plugin showed "Installed" in the Catalog and offered no repair without removing saved secrets.
- `Catalog::update_for` returns the newest compatible entry; Catalog/Installed offer `Install again` (`UpdateCatalog`,
  keeping secrets), non-catalog shows `Broken`. Rejected: uninstall first. Rule: `update_for`, `Page::offer`, `entry`;
  `a_broken_catalog_plugin_has_a_reinstall_entry_and_keeps_its_secrets`,
  `a_broken_catalog_plugin_can_be_installed_again_and_keeps_its_secrets`.
To look at: reinstalling the same accepted version returns straight to `On` without re-asking consent; newer asks again.
## Port forward replacement waits for the old listener to close
Restarting or rebinding a forward raced async listener close and could jump to a random port.
- `Forward::close` cancels and awaits shutdown; `Forwards` serializes per-port teardown via `ports::tunnel::Closing`,
  closing stale binds. Rejected: per-key wait. Tests: `tcp_forward_close_releases_the_local_port_before_returning`,
  `rebinding_or_restarting_a_forward_waits_for_the_old_listener_to_close`.
To look at: `Forward::close` aborts active proxied streams before returning; dropping `Forward` still aborts async.
## GitLab fast-forward projects offer Fast-forward instead of Merge commit
Ignored `merge_method` offered `Merge commit`: `GitLab::full` maps `"ff"` to `Rebase`, named `Fast-forward` in
`merge::label`/`prepare::method_name` (no new variant: 0.11.3). Tests: `gitlab_merge_methods_*`, `a_fast_forward_*`.
To look at: 0.11.3 clients see `Rebase` for `ff`; `rebase_merge` still creates a merge commit.
## Issue transitions name their target state everywhere
Menus, notices and chats showed step names or IDs: `jira::transition_label` uses `to_status` with `(step)` when
different; `apply_transition`/`jira::act` record resolved status. Tests: `transition_label_*`, `transitions_name_*`.
To look at: `RememberMrTransition` keeps `transition.name` (rejected changing it so saved settings still match).
## Host services skip desktop update checks and hide the sidebar row
Services polled GitHub unused and showed a sidebar row Updates hid: `main` skips `update::start` when `headless`;
`update::start`/`can_check`/`menu::update` guard on `serving_host` (no Machines link). Tests: `a_host_service_*`.
To look at: a non-service `--headless` launch that later opens a window checks updates manually via `Check now`.
## Small ones
- `dock::place::widen` guards tight splits and `sizes::menu` clamps; `appearance::reload` checks active theme path.
- `plugins::tab::View::reload` restarts failed TUI tabs; Settings `Reset` resets text size; terminal zoom checks `whole`.
- `ChatView`: `paste` clears selection; `work_key` / `open_resolved_asks` unfold; `standing` orders `paused_council`.
- Council headers/titles cover Issue, Document and Question; `JobDocs::replace` calls `JobLog::reopen`.
- MR/Changes filters stay shown, clear on Escape; `CommitDetails::range` titles ranges; `jql_of`/`JiraView` pager.
- `Page::reset` opens clashing rows inline with `Use them here` (`a_reset_clash_shows_inline_and_reclaims_the_default`).
- `Notice::text` adds `Notice::files` to Copy/Log (`notice_text_and_log_include_conflicted_files`).
- Linux `service::starts_at_login` returns `Ok(None)` when missing; `set_enabled` enables before linger.
- `picker::effective` maps `RepoScope::All` to `Follow` in a mission; `ResultPane` / `Last::of` show `<title> in <env>`.
- `council::timeline` builds lanes from mapped events and keeps `synthesize` in its own lane.
- `devices::changes_after` omits self-authored changes; `ConnectSheet` keeps `way`; Usage Prices notes agent-cost win.
- `terminals::drop_indices` shows the visible neighbour alone; `PluginFile::poll_waiting` shares waits with `Form`.
- `LogParser` handles same-line/named GitLab folds and resets `head.end` on rollback; `JiraView` keeps `jira.source`.
