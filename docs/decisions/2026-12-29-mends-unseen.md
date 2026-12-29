# Hidden views, background loops, and idle work

2026-12-29

To look at: returning to a paused view calls `refresh` once when nothing else held the resource (like `shared_view`),
keeping its last value visible without a loading flash. Check git budgets when toggling quickly between Home and Repos.
To look at: `crates/app/src/sessions/changes.rs` still listens to `On::Status`, and `history/log/rows.rs` still
resolves commit issue keys per drawn row; both were left outside this set.
To look at: bounded job log ranges infer `more` from `Content-Range` on `206` and fall back to `416` when a proxy
omits the total; check proxies that rewrite `Content-Range`.
To look at: live unarchived missions keep paused dock layouts with no LRU cap; `PluginFile::watch_envs` watches
`http-client.env.json` and `http-client.private.env.json` only.
To look at: `ssh -G` caching invalidates on `~/.ssh/config` path, mtime and size, not on files pulled in via `Include`.
To look at: stuck running pipeline watches time out at 12 hours (`MAX_RUN`) instead of 1 hour (`PATIENCE`) because an
existing test expects a 3-hour running pipeline to stay watched; adjust if that test should change.
To look at: `app_activation` uses `cx.defer` to skip inter-window focus switches while keeping single-window leave
and return immediate; window managers that split blur and focus across separate OS turns may still briefly deactivate.
To look at: Jira board cards still clone `BoardData` during render (`jira/board/state.rs`); left untouched here.

## Hidden views let go of their interests

Leaving Merge requests, Pipelines, Docs, Ports, Repositories, Issues, History, Usage, Home or a mission left views and
docks polling the forge, OS ports and git.
- `Interest::hold(seen, cx)` drops the watch and stops polling while keeping the entity and last value; `hold(true)`
  re-attaches like `shared_view` so returning shows the cached screen at once.
- `seen::on` / `seen::tell` deliver visibility from `pages::sync_seen` (via `window::in_sight`), `ToolDocs::set_visible`,
  `DocKind::set_visible`, and `Repository::pick`; Settings `Host` sends `seen::tell` on close and reopen.
- `Services` and `Processes` gate `ports::listening` on a running process; `Today::set_seen` pauses `Field` (`quota`,
  `issues`, and `Plan` in `today/branch.rs`) immediately instead of waiting for `CALM`; archived and deleted missions
  drop mounted dock layouts via `dock::forget_session`.
Rejected: dropping page views on leave (loses scroll, filters and drafts); an LRU cap on live mission docks.
Rule: `Interest::hold`, `seen::tell`, `pages::sync_seen`, `dock::forget_session`, `Services::sync_ports`,
`Plan::set_seen`.
Tests: `holding_false_pauses_polling_while_keeping_the_value`,
`hidden_pages_stop_polling_and_archived_missions_drop_their_docks`,
`mission_services_poll_ports_only_while_seen_with_a_running_process`, `leaving_home_pauses_the_issue_menu_until_back`,
`leaving_idle_home_stops_its_forge_and_plan_watchers_at_once`,
`closed_settings_stop_reloading_accounts_until_reopened`.

## Docs staleness runs git log only when HEAD moves

Every save or focus spawned `git log` per covered doc, and every turn end read docs even with no changed files.
- `kernel::docs::get` subscribes to `On::status_changed` and `On::Head` and caches `newer` commits per `(path, covers)`
  for local `HEAD`; `DocsApp` pauses when hidden; `turn_changes` skips `list_changes` and `Docs::read` when unchanged.
Rejected: rewriting `Docs::load` into one `git log --name-only` pass; dropping `On::Status` on doc edits.
Rule: `kernel::docs::get` (`crates/kernel/src/docs.rs`), `turn_changes` (`crates/kernel/src/session/events.rs`).
Test: `docs_staleness_runs_git_log_only_when_head_moves_and_docs_is_seen`.

## Files and the file tree follow status changes, not every edit

Editing one file reloaded unrelated open file and diff tabs, reloaded the edited file twice, and refreshed hidden trees.
- `content::repo_inputs` uses `On::Head` and `On::File`; `changes::patch` uses `On::Head`, `On::Refs`,
  `On::status_changed`, and `On::File`; `Tree` uses `On::status_changed` and pauses via `hold(false)` when hidden.
Rejected: rewriting directory walks in `git/files.rs`; dropping `On::File` (re-edits to a dirty file keep same status).
Rule: `repo_inputs`, `patch`, `Tree::set_seen`, `Files::sync_tree`.
Test: `editing_one_file_leaves_hidden_tree_and_other_open_tabs_alone`.

## Closed files drop plugin results and edits keep environments

Run responses stayed in global `Results` after closing files or workspaces, and every debounced edit reloaded envs.
- `result::forget_file` drops results once no tab shows the file; `result::forget_workspace` clears forgotten workspaces;
  `PluginFile::watch_envs` observes `On::Environments` and env files rather than reloading on every read.
Rejected: a byte-capped global LRU over closed tabs (retains unmasked secrets); bundling envs into every `ReadResult`.
Rule: `result::forget_file`, `result::forget_workspace`, `PluginFile::watch_envs`.
Test: `closed_file_drops_results_and_edits_do_not_reload_environments`.

## Forge reads pool HTTP connections, cache SSH hosts, and wait for MRs

Forge refreshes spawned `ssh -G` every call, built a fresh `ureq::Agent` per request, and fetched branch pipelines
before `current_mr` settled or on local commits.
- `forge::Cache` holds two shared `ureq::Agent` instances (normal and log timeouts) and an `SshCache` keyed by host,
  `ssh` path, and `~/.ssh/config` path/mtime/size, populated outside the cache lock.
- `Runs::follow` skips pipelines on error; `RepoFacts::follow` drops `HEAD` from `Branch.key`, shares resources, and
  waits for `branch.mr`; `kernel::forge::pipelines` uses `On::Head` only for current-branch lists.
Rejected: caching full `git remote -v` lists, hoisting `GitLab.paths`, GitLab ETags, or removing the 60 s idle poll.
Rule: `Agents` (`crates/core/src/forge/http.rs`), `ssh_host` (`crates/core/src/forge/project.rs`), `Runs::follow`,
`RepoFacts::follow`, `pipelines`.
Tests: `shared_agents_reuse_keep_alive_connections_per_timeout`, `ssh_host_is_cached_until_ssh_config_changes`,
`runs_only_watches_a_missions_repositories`, `mission_waits_for_mr_before_pipelines_and_ignores_local_commits`.

## Background loops stop when idle or stuck

Idle step-by-step or policy-held missions, stuck pipelines, failed report writes, and busy plugins polled forever.
- `session::plan` separates `parked` (policy / step-by-step) from `held` (limit, memory, place), skips the 20 s timer
  for `parked`, wakes on mode (`asks.rs`) and settings (`settings.rs`) changes, and runs `clean_over` after `claiming`.
- `inbox/watch.rs` bounds stuck active pipelines at 12 hours (`MAX_RUN`); `save_report` stops on permanent errors and
  after 10 transient retries; `PluginFile::take_read` caps `read.late` retries at 10.
Rejected: applying 1-hour `PATIENCE` to running pipelines (breaks existing 3-hour test).
Rule: `pass` (`crates/kernel/src/session/plan.rs`), `clean_over` (`plan/run.rs`), `watch_pipeline` (`inbox/watch.rs`),
`save_report` (`inbox.rs`), `PluginFile::take_read` (`files/plugin.rs`).
Tests: `policy_and_step_by_step_holds_do_not_poll_and_wake_on_change`,
`a_stuck_running_pipeline_watch_ends_after_its_limit`,
`save_report_stops_on_permanent_duplicate_error_without_looping`, `late_plugin_reads_stop_after_ten_retries`.

## Targeted eviction on workspace and host removal

Deleting local workspaces, forgetting remote hosts, and idling missions left retained resources and samplers in memory.
- `WorkspaceEdit::Remove` sends `Input::Revoked` for the local scope and drops workspace chat state;
  `session::resources::load` drops samplers of missions without open agents; `Remote::forget` calls `pty::clear_scope`;
  `Fix` keeps one `Option<Task<()>>` instead of a growing `Vec`.
Rejected: a universal `gone()` hook across every small kernel and core map (high churn for minor caches).
Rule: `edit_workspace` (`calls/repos.rs`), `session::resources::load`, `pty::clear_scope`, `Fix` (`council/fixes.rs`).
Tests: `removing_a_local_workspace_revokes_its_retained_resources`,
`load_drops_samplers_of_missions_without_open_agents`, `remote_forget_clears_projected_shells_for_the_scope`.

## Machine-wide History, Usage, and job log ranges

Switching local workspaces dropped `Archive` and `UsageView` data, paired-host heartbeats reloaded Usage every minute,
and large job logs requested unbounded ranges.
- `Archive::sync` and `UsageView` key targets by `Machine`; `UsageView` compares the `usage` pricing block on
  `Settings::observe_shown` and skips reload when unchanged; `Api::log_range` sends bounded `Range` headers.
Rejected: moving `last_seen_at` out of settings (breaks 0.11.3 compatibility); caching whole job logs in host memory.
Rule: `Archive::sync`, `UsageView` (`usage/view.rs`), `Api::log_range` (`forge/http.rs`), `chunk_slice`.
Tests: `switching_local_workspaces_keeps_ledger_shelves`, `switching_local_workspaces_keeps_usage_target_and_report`,
`unrelated_settings_changes_do_not_reload_usage`, `job_log_pages_send_bounded_ranges_on_gitlab_and_github`.

## Small ones

- `Code::render` (`files/code.rs`) requests animation frames only while neither `compare` nor a `form` hides the editor
  (`compare_view_hiding_editor_does_not_spin_animation_frames`,
  `opening_a_form_file_at_a_line_does_not_spin_animation_frames`).
- `Pipelines::landed` (`forge/pipelines.rs`) refreshes jobs only for active, changed, or failed expanded runs and clears
  failed subject placeholders (`finished_expanded_run_stops_refetching_jobs_and_missing_subject_loads_after_fetch`).
- `Ports::follow` rebinds on workspace change and clears removed hosts
  (`ports_rebinds_on_workspace_change_and_stops_when_host_is_removed`).
- `usage/settings.rs` observes `Settings::observe_shown` so remote settings arriving later update the page.
- `app_activation` (`shell/controls.rs`) defers `invalidate::deactivated` and tracks app-level focus so switching
  between Detached windows skips away/activation rescans
  (`switching_between_two_windows_does_not_fire_app_activation`).
- `JiraView::step_detail` (`jira/view.rs`) marks arrow selection at once and delays `IssueView` (`shared_view`) by
  150 ms with one replaceable task (`arrow_steps_in_the_issue_list_load_only_where_selection_rests`).
- Jira board fetches drop `description`/`comment` (`AGILE_FIELDS`), load full detail in `with_full_issue`, and guard
  hidden `JiraView` observers (`a_board_stays_quiet_when_hidden_and_loads_full_issue_on_work_start`).
- Failed worktree merge checks cache `Merged::Unknown` per `MergedKey` until the branch, head, or connection changes
  (`a_worktree_whose_main_cannot_answer_is_not_asked_again_until_it_changes`).
- `sync::families` deduplicates folder Fetch-all and Prune-all per repository family, and `Kind::Prune` coordinates
  through `State.sync` (`folder_fetch_and_prune_all_deduplicate_worktrees_and_coordinate_with_bulk_sync`).
- Compare validates typed commits via `Call::CheckCompareBase` (`level: 4`, `git merge-base` only) and falls back to
  `CompareFiles` on older hosts (`typing_a_commit_in_compare_checks_merge_base_without_status_or_diff`).
