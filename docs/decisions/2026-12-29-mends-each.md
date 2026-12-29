# Honest checks, file stamps, partial batches, cut lists, branch filters and isolated faults

2026-12-29

## Checks count only for the pushed commit
Unpushed commits on a branch with an open MR still showed "Checks passed, ready to merge" and Home listed it ready.
`RepoFacts::{at, pipeline}` check `status.ahead` and `mr.head_sha == status.head`; unpushed commits show `At::Ahead`
with `Push`, `Outcome::Pushed` invalidates `On::Mrs`/`On::Pipelines`, and checks stay `Unread` until `head_sha`
catches up. Rejected: matching pipeline `sha` to `HEAD` (GitLab merged-result runs use a merge commit).
Held by: `RepoFacts::{at, pipeline}` (`sessions/mission/facts.rs`), `acceptance::apply_row`.
Test: `unpushed_commits_on_a_request_wait_to_be_pushed_before_checks_pass` (`person/missions.rs`).
To look at: after a push, `head_sha` can lag a few seconds; `current_mr` polls every 5 minutes unless refreshed.

## Refused side facts leave a merge request readable
Denied approvals or private forks failed the whole MR page with 403/404. `optional` in `core/src/forge/http.rs` drops
401/403/404 on side lookups only (approvals, fork/pipeline projects, GitHub runs/reviews), keeping network/5xx errors.
Rejected: swallowing all side errors (hides broken links and drops "Delete the branch" randomly).
Held by: `optional` (`core/src/forge/http.rs`), `GitLab::{full, project_of}`, `GitHub::full`.
Test: `a_refused_side_question_leaves_a_request_readable` (`core/src/forge/tests.rs`).
To look at: `optional` checks the status prefix of `Error::Other`; 403 rate limits return "Rate limited; ..." earlier.

## Seen ticks stamp the file per comparison once the diff lands
Seen marks kept only line counts across all comparisons and ticked before load. `changes.seen` is keyed by
`(workspace, session, comparison)` storing disk `(len, mtime)` via `Call::FileStamps` (level 2) for Base/Uncommitted,
`(start, end)` for Last turn, and counts only for older hosts; `Pane` emits `Landed` and `Changes::pick` ticks on it.
Rejected: hashing bytes per status refresh or reusing the old `ui_state` key.
Held by: `Changes::{stamp_of, seen_landed}` (`sessions/changes/opened.rs`), `files::stamps`.
Test: `seen_ticks_follow_each_comparison_and_clear_when_a_file_changes` (`person/diffs.rs`).
To look at: `Want::File` from Mission passes `mark: false` to keep panel clicks unticked; coarse mtime can tie.

## Capped MR lists and threads search on the server or say they are cut
Over 50 open MRs hid older matches and gave "No merge requests match"; GitHub threads dropped replies past 100.
`GitHub::mrs` uses GraphQL `search(type: ISSUE, first: 50)` for Mine/Review/Assigned (case-insensitive logins);
`MrList` shows "The 50 changed last", and `MrList::no_match` says only those 50 were searched with `Open on the web`.
`Thread.more` (`serde(default)`) shows "More on the web" when GitHub `comments.pageInfo.hasNextPage` is true.
Rejected: client-side paging of all PRs/comments or wrapping wire lists (burns quota / breaks older hosts).
Held by: `GitHub::{mrs, threads}`, `MrList::{collect_mrs, no_match}`, `Thread::render`.
Tests: `github_filtered_lists_use_search_and_match_logins_without_case`, `github_threads_from_graphql_*`,
`a_busy_github_repository_finds_my_requests_and_tells_when_the_list_is_cut` (`person/reviews.rs`).
To look at: GitHub search caps at 30 req/min (Home paces via 20 s / 60 s polls) and can lag behind a new PR.

## Pipeline branch filtering queries the chosen branch and flags unpushed HEAD
Unpushed or detached branches showed every branch under "Current branch", local tracking SHAs hid unfetched runs, and
picking a branch filtered only the 20 latest repo-wide runs. `ForgeRead::Pipelines` adds `branch: Option<String>`
(`serde(default)`); `list_pipelines` queries by branch without SHA and returns empty on an unpushed current branch
(`none_empty` shows "This branch is not pushed" with `All branches`); `resources::pipelines` sets `all: true` with
`branch` so older hosts fall back cleanly. Rejected: replacing `all` with an enum (breaks older hosts).
Held by: `list_pipelines` (`core/src/forge/mod.rs`), `forge::pipelines` (`kernel/src/forge/resources.rs`), `Pipelines`.
Tests: `branch_pipelines_come_from_the_source_project_and_actions_use_the_pipelines_project`,
`branch_filtering_asks_the_forge_and_names_an_unpushed_branch` (`person/pipelines.rs`).
To look at: `run_pipeline_says_why_it_cannot_start` now expects "This branch is not pushed" on detached HEAD.

## File history follows renames without a graph and starts from uncommitted orig_path
Single-file history stopped at renames and uncommitted renames showed "No commits match." `log_args` runs `--follow`
without `--date-order`, `--parents` or `Graph` for one file (folders keep `--parents` and the graph);
`files::history_path` maps uncommitted renames to `orig_path` from status or `DiffDoc`.
Rejected: pairing `--follow` with `--parents` or `--date-order` (git prunes commits before rename following runs).
Held by: `is_single_file`/`log_args` (`core/src/git/log.rs`), `files::history_path` (`app/src/files/changes.rs`).
Tests: `file_history_follows_renames`, `the_history_of_a_file_and_of_its_lines_is_read` (`person/log.rs`).
To look at: `path_filter_rewrites_parents_and_keeps_the_graph` switched from single file `"x"` to folder `"dir"`.

## Cut job logs and compacted transcripts tell what was left out
Read-only transcripts stopped at compaction silently, and `Job.log` cut pages/tails at 32 KB with no mark.
`claude::history` follows `logicalParentUuid` when `read_only` with "The conversation was compacted here" (resume
stays cut); `format_earlier` caps handover Markdown at `TEXT_MAX`, keeping newest messages with an omission note.
`slice_job_log` ends cut pages and tails with the omitted line count and `page`/`tail` guidance.
Rejected: changing `Job.log` to byte-offset paging (changes schema) or uncapping handover files.
Held by: `history` (`core/src/claude/history.rs`), `format_earlier` (`calls/chat/open.rs`), `slice_job_log`.
Tests: `a_compacted_session_starts_at_its_boundary`, `earlier_handover_keeps_the_newest_messages_within_its_limit`,
`cut_job_log_pages_and_tails_report_omitted_lines`, `forge_reads_mr_diff_issue_and_job_logs`.
To look at: `Job.log(page:)` still steps 200 lines per page; long lines cut mid-page need `tail:` to read the end.

## Bulk History actions skip unreachable missions and act one by one
Offline or blocked missions aborted bulk History actions. `archive::bulk::partition` lists skipped reasons; `Delete`
deletes one id at a time and reports per-mission failures. Rejected: changing `EditSession::Delete` on the wire.
Held by: `partition` (`archive/bulk.rs`), `Delete::confirm` (`sessions/delete.rs`).
Test: `bulk_history_acts_on_reachable_missions_when_a_machine_is_away` (`person/past.rs`).
To look at: sequential deletes take the session lock per mission; closing the window mid-batch leaves the rest.

## Usage merges each machine as it answers
Usage waited for all machines before drawing. `UsageView::reload` drains `FuturesUnordered` and fills pending remotes
from saved copies with `counting` so none count twice. Rejected: a timeout or remote price sync.
Held by: `UsageView::reload`, `combine_reports` (`usage/view.rs`).
Test: `a_slow_machine_does_not_hold_back_local_usage_or_double_count_cache`.
To look at: a single selected slow remote with a saved copy waits for its reply before drawing.

## Store reads isolate broken items without falling back
One broken item broke Sharing and other items of that kind. `RepoStore::list` returns per-entry `Result<Item, Fault>`,
`list_all` catches folder faults (`Sharing.faults`, `serde(default)`), and `load`/`find` resolve only the named item
without falling back to built-ins. Rejected: skipping broken overrides on `load` or hiding folder errors from `list`.
Held by: `RepoStore::{list, list_all, find, load}` (`core/src/store/listing.rs`), `sharing::read`, `Page::broken`.
Tests: `list_and_load_isolate_faulty_items_without_falling_back`, `a_broken_store_item_leaves_sharing_readable`.
To look at: `RepoStore::list` still fails on a broken scope folder while Sharing uses `list_all` to keep other kinds.

## Multi-repo mission setup remembers drops and saves each switch
Retries re-added dropped repos, skipped failed members, and failed rebase switches left stale manifests.
`Workset.dropped` (`serde(default)`) records dropped repos; `begin_worktrees` skips them, retries unready members and
returns `Error::Cancelled`; `assemble` persists each switch immediately. Rejected: returning `Cancelled` from `assemble`.
Held by: `begin_worktrees` (`sessions/beginning.rs`), `assemble` (`sessions/provision/assembly.rs`).
Tests: `begin_worktrees_retries_failed_members_skips_dropped_and_returns_cancelled`,
`rebase_assemble_persists_each_switched_repo_before_later_failure`.
To look at: a dropped repo stays out of setup retries until explicitly added back via `assemble` or `add_existing`.

## Pipeline jobs poll while active and surface load errors
Running checks froze at 0 of N and failed jobs hid behind "A check failed". `forge::jobs` takes `active` for 5 s
`Resource::set_poll` (off when done); errors show "The checks could not be read" with Try again; `acts::fix` awaits
`pipeline_jobs`. Rejected: manual refresh loops. Held by: `forge::jobs`, `set_poll`, `RepoFacts`.
Tests: `pipeline_jobs_poll_only_while_active_and_held`,
`running_checks_update_as_jobs_end_and_failed_jobs_recover_on_retry`.
To look at: a failing job shows Fix it mid-run; Checks hides empty repo headers until jobs load.

## Truncated issue boards page active work and say when cut
Boards stopped at 50, 100 or 200 issues silently while Linear loaded old done issues without paging. `BoardData.more`
(`serde(default)`) marks capped Jira, plugin fallback (200) and Linear (10 pages, 14-day done cutoff) boards; the board
shows "Not all issues are shown". Rejected: unbounded paging or wrapper wire types. Held by: `jira/board.rs`,
`linear.rs`, `PluginTracker::board`, `render_columns`. Tests: `a_cut_board_says_not_all_issues_are_shown`.
To look at: third-party tracker plugins that omit `more` report false; Linear team paging caps at 1,000 teams.

## Small ones
- Damaged plugin binary (`catalog/binary.rs`): remove failed cache and re-download; `prebuilt_binary_is_downloaded_*`.
- Mixed-case URL (`forge/http.rs`): `same_base` matches scheme/host case-insensitively; `github_link_pagination_*`.
- Relay accept loop (`server/src/main.rs`): log accept errors, sleep 100 ms, continue. To look at: no live loop test.
- Comparison ref scope (`sessions/changed.rs`): `Changed::follow(chosen)` keeps Mission on `member.base_ref()`.
- Sequential delete (`sessions/delete.rs`): stop on cancel and name remaining missions (`deleting_many_missions_*`).
- Worktree removal (`worktrees/remove.rs`): keep sheet open while reading/errored/blocked, scope by tree.
- File tree (`git/files.rs`): skip unreadable subdirs, fail only on root. To look at: Unix test skips under root.
- Git log (`git/log.rs`, `runner.rs`): flush every 200 ms via `Opts::tick` and on error; hash filter before row cap.
- Git pull (`git/pull.rs`): error on unfinished op, detached HEAD or gone upstream (`pull_all_counts_only_*`).
- Package scripts (`processes/scripts.rs`, `form.rs`): skip bad `package.json`, keep `Add a check` in all branches.
- Plugin file takers (`files/plugin.rs`): clear `file` on error for reconnect retry (`a_plugin_file_opened_*`).
- Commit details (`history/details.rs`): retryable `Branches` errors and `Try again` for details load errors.
- Branch issue commits (`jira/chip.rs`): pause `own_commits` retries on error until a workspace event clears it.
- Merged worktrees (`repos/list.rs`, `git/compare.rs`): include main counts and fetch tick in `MergedKey`.
- Live History (`archive/transcript.rs`, `chats.rs`): evict growing row cache, wait while refreshing cached chats.
- Plugin settings (`core/src/plugins.rs`): clear MCP tool cache in both `set_setting` branches.
- Markdown images (`kit/src/markdown.rs`, `prepare.rs`): key `kept` by URL, prune removed/failed web loads on reload.
- Custom background (`ground/scene.rs`, `settings/ground.rs`): `retry_picture` clears picture `asked` on re-pick.
- Quick-open cache (`search/quick.rs`): bump a revision on `invalidate` so stale walks are not cached.
- Theme live reload (`core/src/themes.rs`): include SHA-256 content hash in `Stamp` for same-tick same-size edits.
- Usage Chats table (`usage/table.rs`): show "The first 100 of N" under Chats when `by_session` exceeds 100.
