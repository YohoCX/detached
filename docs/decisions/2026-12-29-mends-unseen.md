# Hidden views stop polling and stale reloads

2026-12-29

To look at: returning to a paused view calls `refresh` once when no other interest held the resource (matching
`shared_view`), while keeping its last value visible without a loading flash. Watch whether quick switching between
Home and Repositories stays within git budgets when `Today` holds comparison bases and acceptance previews.
To look at: `crates/app/src/sessions/changes.rs` still listens to `On::Status` and was left outside this set.
To look at: bounded job log ranges infer `more` from `Content-Range` on `206`, falling back to a trailing `416`
when a proxy omits the total length; check real proxies that alter `Content-Range`.
To look at: archiving or deleting a mission drops its mounted dock layout, while live unarchived missions stay mounted
(paused while hidden) with no LRU cap on their count.
To look at: `PluginFile::watch_envs` watches `http-client.env.json` and `http-client.private.env.json` up to the repo
root, plus settings and `OpenedAnew`; another environment filename would need a matching input or a refresh.

## Hidden views let go of their interests

Visiting Merge requests, Pipelines, Docs, Ports, Repositories, Issues, History, Usage or a mission left its views and
docks polling the forge, OS listening ports and git forever after leaving or archiving the mission.

- `Interest::hold(seen, cx)` drops the resource watch and stops polling when `seen` is false while keeping the entity
  and its last value; `hold(true, cx)` re-attaches like `shared_view` so returning shows the cached screen at once.
- One small registry (`seen::on` and `seen::tell`) delivers visibility by view type from `pages::sync_seen` (checking
  `window::in_sight` across all windows, floats and Settings covers), `ToolDocs::set_visible`, `DocKind::set_visible`,
  and `Repository::pick`.
- `Services` and `Processes` also gate `ports::listening` on a running process in scope.
- `Today::set_seen` pauses `Field` (`quota`, `trackers`, `issues`), and Settings `Host` sends `seen::tell` on close
  and reopen so cached `accounts`, `env` and `project` draft views stop reloading while closed.
- Archived, deleted and ended missions persist drafts and saved layout, mark their tabs hidden, and drop their mounted
  dock layouts through `dock::forget_session`.

Rejected: dropping page views when navigated away (loses scroll, filters, open rows and unsent drafts); an LRU cap on
live mission docks (adds eviction churn once hidden docks pause); rewriting every timer as a resource.

Rule: `Interest::hold` (`crates/kernel/src/resource.rs`), `seen::on` and `seen::tell` (`crates/app/src/seen.rs`),
`pages::sync_seen` (`crates/app/src/pages.rs`), `dock::forget_session` (`crates/app/src/dock/tabs.rs`), and
`Services::sync_ports` (`crates/app/src/sessions/mission/group.rs`).
Tests: `holding_false_pauses_polling_while_keeping_the_value`,
`hidden_pages_stop_polling_and_archived_missions_drop_their_docks`,
`mission_services_poll_ports_only_while_seen_with_a_running_process`, `leaving_home_pauses_the_issue_menu_until_back`,
`closed_settings_stop_reloading_accounts_until_reopened`.

## Docs staleness runs git log only when HEAD moves

After viewing a repository's Docs tab once, every file save or window focus spawned two sequential `git log` commands
per covered doc, and every turn end read all docs from disk even when the turn changed no files.

- `kernel::docs::get` subscribes to `On::status_changed` and `On::Head` and caches each covered doc's `newer` commits
  by `(path, covers)` for the current `HEAD` on local repos. When `HEAD` matches and every covered doc is cached, it
  reads texts with `Docs::read` without spawning git.
- `DocsApp` pauses its interest when hidden; `turn_changes` skips `list_changes` when `end == start` and skips
  `Docs::read` when `files.is_empty()`.

Rejected: collapsing `Docs::load` into one `git log --name-only` pass (unneeded once unchanged-`HEAD` reloads run zero
git commands and hidden tabs stay paused); dropping `On::Status` (editing a doc's text before committing must still
refresh the Docs tab).

Rule: `kernel::docs::get` (`crates/kernel/src/docs.rs`) and `turn_changes` (`crates/kernel/src/session/events.rs`).
Test: `docs_staleness_runs_git_log_only_when_head_moves_and_docs_is_seen`.

## Files and the file tree follow status changes, not every edit

Editing one file reloaded every unrelated open file and diff tab, reloaded the edited file twice (`On::File` then
`On::Status`), and refreshed the file tree even when the tree pane was hidden.

- `content::repo_inputs` listens to `On::Head` and `On::File`; `changes::patch` listens to `On::Head`, `On::Refs` for
  revision sides, `On::status_changed` for index sides and `On::File` for worktree sides; `Tree` listings listen to
  `On::status_changed`.
- Creating or moving a private plugin file emits `invalidate::status_changed` so `tree.private` refreshes.
- `Tree` takes initial visibility and pauses its interests via `hold(false)` whenever the tree or `Files` view hides.

Rejected: rewriting the two directory walks in `crates/core/src/git/files.rs` (left as-is to stay small); dropping
`On::File` (further edits to an already-modified file do not change git status and must still reload that tab).

Rule: `repo_inputs` (`crates/app/src/files/content.rs`), `patch` (`crates/app/src/files/changes.rs`), `Tree::set_seen`
(`crates/app/src/files/tree.rs`), and `Files::sync_tree` (`crates/app/src/files/view.rs`).
Test: `editing_one_file_leaves_hidden_tree_and_other_open_tabs_alone`.

## Closed files drop plugin results and edits keep environments

Run responses (including unmasked secrets up to 2 MB per mark) stayed in the global `Results` map for the whole app
session after closing files or workspaces, and every debounced edit of a plugin file reloaded all environments.

- `result::forget_file` runs deferred on tab close and preview replace and drops a file's results once no remaining
  open tab shows it; `result::forget_workspace` clears a workspace's results when forgotten.
- `PluginFile` watches environments through a `resource::named_for_view` interest on `On::Environments`,
  `http-client.env.json` and `http-client.private.env.json` (`On::File`), refreshed on settings changes, checkout
  switches (`OpenedAnew`), and saving filled variables rather than on every `files/read`.

Rejected: keeping a byte-capped global LRU over closed tabs (closed tabs should not retain unmasked secrets); bundling
environment lists into every `ReadResult` wire reply.

Rule: `result::forget_file` and `result::forget_workspace` (`crates/app/src/files/result.rs`), and
`PluginFile::watch_envs` (`crates/app/src/files/plugin.rs`).
Test: `closed_file_drops_results_and_edits_do_not_reload_environments`.

## Forge reads wait for the MR and ignore local commits

Opening a mission fetched branch pipelines before `current_mr` settled, local commits hit the forge, and an errored
`current_mr` in `Runs` still subscribed to branch pipelines. `Runs::follow` now skips `pipelines` on error,
`RepoFacts::follow` drops `HEAD` from `Branch.key`, shares resources (`refresh: false`), and waits for `branch.mr`, and
`kernel::forge::pipelines` listens to `On::Head` only for current-branch lists. Rejected: removing the 60 s idle poll
in `Resource::poll` (needed for server-started runs).
Rule: `Runs::follow` (`crates/app/src/forge/runs.rs`), `RepoFacts::follow` (`crates/app/src/sessions/mission/facts.rs`),
`pipelines` (`crates/kernel/src/forge/resources.rs`).
Tests: `runs_only_watches_a_missions_repositories`, `mission_waits_for_mr_before_pipelines_and_ignores_local_commits`.

## Machine-wide History and Usage keep data across workspaces

Switching local workspaces embedded the workspace id in `Scope::local`, making `Archive` and `UsageView` drop and
re-fetch every machine's data. `Archive::sync` now matches shelves by `Machine` (rebuilding a remote shelf only if its
`Remote` is gone) and skips `reload` when `seen` changes workspace; `UsageView` keys `Target::One` and `set_machines`
by `Machine`. Rejected: keeping `Archive` across `pages::reset` (workspace switches must still close loose chats).
Rule: `Archive::sync` (`crates/app/src/sessions/archive.rs`), `UsageView::set_machines` (`crates/app/src/usage/view.rs`).
Tests: `switching_local_workspaces_keeps_ledger_shelves`, `switching_local_workspaces_keeps_usage_target_and_report`.

## Job log pages ask for bounded byte ranges

Paging a large job log in 4 MB chunks sent no `Range` on GitHub and open-ended `bytes=offset-` on GitLab.
`Api::log_range` now sends `Range: bytes=offset-(offset+limit-1)` when bounded (for GitLab and GitHub's signed URL),
keeps `200` slicing as fallback, and reads `Content-Range` on `206` so `chunk_slice` keeps `more` and UTF-8 boundaries.
Rejected: caching whole logs in host memory (bounded ranges avoid transferring unread bytes).
Rule: `Api::log_range` (`crates/core/src/forge/http.rs`), `chunk_slice` (`crates/core/src/forge/log.rs`).
Test: `job_log_pages_send_bounded_ranges_on_gitlab_and_github`.

## Small ones

- `Code::render` (`crates/app/src/files/code.rs`) checks `restored` and `center` and requests animation frames only
  when neither `compare` nor a plugin `form` hides the editor
  (`compare_view_hiding_editor_does_not_spin_animation_frames`,
  `opening_a_form_file_at_a_line_does_not_spin_animation_frames`).
- `Pipelines::landed` (`crates/app/src/forge/pipelines.rs`) refreshes jobs only for active runs, status changes, or
  expanded runs whose last job load errored, while manual `Refresh` still refreshes expanded runs; `load_subjects`
  clears `None` placeholders on error and `retry_subjects` clears them on `Refresh` and `Event::Status`
  (`finished_expanded_run_stops_refetching_jobs_and_missing_subject_loads_after_fetch`).
- `Ports::follow` (`crates/app/src/remote/ports/page.rs`) tracks its `ScopeId`, rebinds on workspace change, and clears
  removed hosts while `host_for` (`crates/app/src/remote/api.rs`) returns `None` for removed hosts
  (`ports_rebinds_on_workspace_change_and_stops_when_host_is_removed`).
- `usage/settings.rs` uses `Settings::observe_shown` so remote settings arriving later still update the page.
