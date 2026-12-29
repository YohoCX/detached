# Honest checks, file stamps, partial batches, GitHub search and isolated faults

2026-12-29

## Checks count only for the pushed commit

When an agent made another commit on a branch with an open merge request, the mission card still said "Checks passed,
ready to merge" and Home listed it as ready. `RepoFacts::at` and `RepoFacts::pipeline` now check both `status.ahead`
and `mr.head_sha == status.head`. With unpushed commits, the card shows `At::Ahead` with `Push`; `Action::Push`
pushes when unmerged and `Outcome::Pushed` invalidates `On::Mrs` and `On::Pipelines`. Until `head_sha` catches up,
checks stay `Unread` and `pipeline::keep` stores nothing.
Rejected: comparing each pipeline run's `sha` with `HEAD`, because GitLab merged-result pipelines carry a merge commit.
Held by: `RepoFacts::at`, `RepoFacts::pipeline` (`app/src/sessions/mission/facts.rs`), `acceptance::apply_row`.
Test: `unpushed_commits_on_a_request_wait_to_be_pushed_before_checks_pass` (`app/tests/person/missions.rs`).
To look at: after a push, `head_sha` can lag a few seconds; `current_mr` polls every 5 minutes unless refreshed.

## Refused side facts leave a merge request readable

Opening a merge request from a private fork or with denied approvals or CI runs failed the whole page with 403/404.
`optional` in `core/src/forge/http.rs` drops 401/403/404 replies on side lookups only (GitLab approvals and fork or
pipeline projects; GitHub runs, reviews and forks), keeping rate limits, 5xx and network faults as errors. Refused
side lookups leave fork path empty, `can_delete_source_branch` false, approvals empty and pipeline unset.
Rejected: swallowing all side-call errors, which would hide a broken link or 500 and drop "Delete the branch" randomly.
Held by: `optional` (`core/src/forge/http.rs`), `GitLab::full`, `GitLab::project_of`, `GitHub::full`.
Test: `a_refused_side_question_leaves_a_request_readable` (`core/src/forge/tests.rs`).
To look at: `optional` checks the status prefix of `Error::Other`; 403 rate limits return "Rate limited; ..." earlier.

## Seen ticks stamp the file per comparison once the diff lands

Ticking a file as seen in Changes kept only `(added, removed)` counts across all three comparisons and ticked before
the diff loaded, so same-line-count edits kept ticks, binaries tied forever and Last turn ticked Base too. Seen marks
now live under `changes.seen` keyed by `(workspace, session, comparison)` storing a `Stamp`: disk `(len, mtime)` via
`Call::FileStamps` (level 2) for Base and Uncommitted, `(start, end)` for Last turn, and line counts only for older
hosts. `Pane` emits `Landed` once parsed, and `Changes::pick` ticks only on content.
Rejected: hashing bytes on every status refresh (heavy on binaries) or reusing the old `ui_state` key.
Held by: `Changes::stamp_of`, `Changes::seen_landed` (`app/src/sessions/changes/opened.rs`), `files::stamps`.
Test: `seen_ticks_follow_each_comparison_and_clear_when_a_file_changes` (`app/tests/person/diffs.rs`).
To look at: `Want::File` from Mission passes `mark: false` to keep panel clicks unticked; coarse mtime can tie.

## GitHub filtered lists search on the server and tell when cut

With over 50 open GitHub PRs, Mine, Review requested and Assigned filtered the 50 latest locally with case-sensitive
logins, dropping older matches. `GitHub::mrs` now runs GraphQL `search(type: ISSUE, first: 50)` for those three views,
compares logins ASCII case-insensitively, and `MrList` shows "The 50 changed last" whenever any repo hits `forge::LIST`.
Rejected: paging all open PRs client-side (burns quota) or wrapping wire responses (breaks older hosts).
Held by: `GitHub::mrs` (`core/src/forge/github.rs`), `MrList::collect_mrs` (`app/src/forge/mr_list.rs`).
Tests: `github_filtered_lists_use_search_and_match_logins_without_case`,
`a_busy_github_repository_finds_my_requests_and_tells_when_the_list_is_cut` (`app/tests/person/reviews.rs`).
To look at: GitHub search caps at 30 req/min (Home paces via 20 s / 60 s polls) and can lag behind a new PR.

## Bulk History actions skip unreachable missions and act one by one

Bulk delete and worktree removal in History aborted whole batches when any mission lived on an offline machine or
blocked deletion. `archive::bulk::partition` splits reachable missions from skipped ones and lists reasons in both
sheets; `Delete::confirm` deletes one mission id at a time and reports per-mission failures without stopping the rest.
Rejected: changing `EditSession::Delete` on the wire to return per-id results, which would break older hosts.
Held by: `partition` (`app/src/sessions/archive/bulk.rs`), `Delete::confirm` (`app/src/sessions/delete.rs`).
Test: `bulk_history_acts_on_reachable_missions_when_a_machine_is_away` (`app/tests/person/past.rs`).
To look at: sequential deletes take the session lock per mission; closing the window mid-batch leaves the rest.

## Usage merges each machine as it answers

Opening Usage waited for all machines before drawing anything. `UsageView::reload` now drains `FuturesUnordered` and
re-merges on each reply, filling pending remotes from their saved copy with a `counting` note so none count twice.
Rejected: a timeout (still blocks local numbers) or remote price sync (left out).
Held by: `UsageView::reload`, `combine_reports` (`app/src/usage/view.rs`).
Test: `a_slow_machine_does_not_hold_back_local_usage_or_double_count_cache`.
To look at: a single selected slow remote with a saved copy waits for its reply before drawing.

## Store reads isolate broken items without falling back

One symlinked or broken item turned the whole Sharing tab into an error and broke agent loads of every other item of
that kind. `RepoStore::list` now returns per-entry `Result<Item, Fault>`, `RepoStore::list_all` also catches folder
faults for `sharing::read` (`Sharing.faults`, `serde(default)`), and `RepoStore::load` and `find` resolve only the
requested name directly. A faulty item still shadows lower scopes and never falls back to another scope or built-in.
Rejected: silently skipping broken items on `load` (would run built-ins behind a broken override) or hiding folder
errors from `list` (Processes must still report an unreadable folder).
Held by: `RepoStore::{list, list_all, find, load}` (`core/src/store/listing.rs`), `sharing::read`, `Page::broken`.
Tests: `list_and_load_isolate_faulty_items_without_falling_back`, `a_broken_store_item_leaves_sharing_readable`.
To look at: `RepoStore::list` still fails on a broken scope folder while Sharing uses `list_all` to keep other kinds.

## Multi-repo mission setup remembers drops and saves each switch

Retrying a partially prepared mission re-added dropped repos and skipped failed members, stopping between two repos
sent the held message short a repo, and a failed rebase switch on repo 2 left repo 1 switched with a stale manifest.
`Workset.dropped` (`serde(default)`) records repos taken out by `drop_member` or `remove_member` and clears when
explicitly added back; `begin_worktrees` skips dropped repos, always retries pre-existing unready members after
assembling missing ones, and returns `Error::Cancelled` on cancel; `assemble` persists each switched repo's `base_sha`
and `CopyFailed` state immediately after `restart::switch`.
Rejected: returning `Error::Cancelled` from `assemble` itself, as agent assembly keeps partial ready trees on cancel.
Held by: `begin_worktrees` (`core/src/sessions/beginning.rs`), `assemble` (`core/src/sessions/provision/assembly.rs`).
Tests: `begin_worktrees_retries_failed_members_skips_dropped_and_returns_cancelled`,
`rebase_assemble_persists_each_switched_repo_before_later_failure`.
To look at: a dropped repo stays out of setup retries until explicitly added back via `assemble` or `add_existing`.

## Pipeline jobs poll while active and surface load errors

Running checks froze at 0 of N until the run ended, and a failed jobs load hid behind "A check failed" with Fix it
making up a name. `forge::jobs` takes `active` for `Resource::set_poll` (5 s active, off when done); `loaded_jobs`
peeks safely. `RepoFacts::refresh` reloads jobs; errors show "The checks could not be read" with Try again; `acts::fix`
awaits `pipeline_jobs`. Rejected: manual view refresh loops. Tests: `pipeline_jobs_poll_only_while_active_and_held`,
`running_checks_update_as_jobs_end_and_failed_jobs_recover_on_retry`. Held by: `forge::jobs`, `set_poll`, `RepoFacts`.
To look at: a failing job shows Fix it mid-run; Checks hides empty repo headers until jobs load.

## Small ones

- Relay accept loop (`server/src/main.rs`): log `listener.accept()` errors, sleep 100 ms and continue instead of
  exiting `main`; allowlist locking stays as it was. To look at: no automated test covers the live port 443 loop.
- Comparison ref scope (`app/src/sessions/changed.rs`): `Changed::follow` takes `chosen: bool` so Changes reads
  `Repo::compare` while `Mission::Facts` compares `member.base_ref()`;
  `a_comparison_chosen_in_changes_leaves_the_mission_alone` (`app/tests/person/diffs.rs`).
- Sequential mission delete (`sessions/delete.rs`): stop on cancel and name remaining missions;
  `deleting_many_missions_keeps_drafts_of_the_gone_when_one_fails` (`person/past.rs`).
- Worktree removal (`settings/worktrees/remove.rs`, `remove/view.rs`): keep sheet open while reading, errored or any
  row `stays()`, hold `Remove…` during read, scope by `tree.scope`;
  `worktree_removal_sheet_stays_open_for_blocked_and_ticked_trees` (`person/trees.rs`).
- File tree (`core/src/git/files.rs`): skip unreadable subdirs/entries, fail only on unreadable root;
  `an_unreadable_subdirectory_does_not_abort_the_tree`. To look at: Unix test skips under root.
- Git log (`core/src/git/log.rs`, `runner.rs`, `history/log/view.rs`): flush every 200 ms via `Opts::tick` and on
  error, keep rows under a banner, uncap cancellable log time, filter hashes before row cap;
  `slow_log_streams_by_time_and_keeps_rows_before_an_error`, `hash_search_finds_commits_past_the_row_cap`.
- Git pull (`core/src/git/pull.rs`, `status.rs`): error on unfinished op, detached HEAD, gone upstream or `rev-list`
  failure without changing `PullResult`; `pull_all_counts_only_updated_repositories_and_says_why_others_stayed`.
- Package scripts (`core/src/processes/scripts.rs`, `app/src/processes/form.rs`): skip bad `package.json` and keep
  `Add a check` in all branches; `a_broken_package_json_keeps_check_suggestions_and_manual_add`.
- Plugin file takers (`app/src/files/plugin.rs`): clear `file` on `plugin_files_takers` error if still attached to the
  same file so reconnect re-queries takers; `a_plugin_file_opened_from_a_draft_offline_attaches_after_reconnect`.
- Commit details (`app/src/history/details.rs`): split `Branches` state so failed branch lookup stays clickable with
  its error tip, and add `Try again` for details load and refresh errors;
  `commit_details_branches_and_load_errors_can_be_retried`.
- Branch issue commits (`app/src/jira/chip.rs`): keep `loaded` and `subjects` on `own_commits` error, pause retries in
  `failed` until a workspace event clears it; `a_commit_issue_chip_recovers_after_a_lost_line_without_spinning`.
- Merged worktrees (`repos/list.rs`, `rows.rs`, `git/compare.rs`): include main counts and fetch tick in `MergedKey`,
  share `DEFAULT_BRANCHES` with `is_merged_into`; `merged_worktrees_show_after_fetch_without_pulling`.
- Live History transcript (`archive/transcript.rs`, `chats.rs`): evict the last row's cached Markdown on growth and
  wait while refreshing cached chats; `history_shows_new_words_in_the_last_message_of_a_live_chat`.
- Plugin settings (`core/src/plugins.rs`): clear MCP tool disk cache in both `set_setting` branches;
  `set_setting_clears_mcp_tool_cache_for_installed_and_dev_plugins`.
- Markdown images (`kit/src/markdown.rs`, `prepare.rs`): key `kept` by URL, prune removed loaders and failed web loads
  on `set_text`; `removed_images_drop_their_loaders_and_failed_web_images_retry_on_reload`.
