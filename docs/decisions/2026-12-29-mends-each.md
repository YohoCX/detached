# Honest checks, file stamps, partial batches and GitHub search

2026-12-29

## Checks count only for the pushed commit

When an agent made another commit on a branch with an open merge request, the mission card still said
"Checks passed, ready to merge" and Home listed the mission as ready. Merging on the server left the last
commit out.

`RepoFacts::at` and `RepoFacts::pipeline` now check both `status.ahead` and `mr.head_sha == status.head`.
With unpushed commits on a tracked branch, the card shows `At::Ahead` (`n commits to push`) with a `Push`
button; `Action::Push` pushes the worktree branch when not yet merged into the target, and `Outcome::Pushed`
publishes `On::Mrs` and `On::Pipelines`. Until the server reports the new `head_sha`, checks stay `Unread`
and `pipeline::keep` stores nothing, so Home keeps the mission out of Ready to ship.

Rejected: comparing each pipeline run's `sha` with the checkout head, because GitLab merged-result pipelines
carry the SHA of a merge commit and would stay unread forever.

Held by: `RepoFacts::at`, `RepoFacts::pipeline` (`crates/app/src/sessions/mission/facts.rs`),
`acceptance::apply_row` (`crates/core/src/sessions/acceptance.rs`).
Test: `unpushed_commits_on_a_request_wait_to_be_pushed_before_checks_pass` (`crates/app/tests/person/missions.rs`).
To look at: after a push, the server may take a few seconds before `head_sha` catches up; `current_mr` only
polls every 5 minutes unless the person clicks "Look again" or the forge pushes a refresh.

## Refused side facts leave a merge request readable

Opening a merge request from a private fork, or where approvals or CI runs were denied, failed the whole page
with 403 or 404 so the person could not read, comment or merge it.

`optional` in `crates/core/src/forge/http.rs` drops 401, 403 and 404 replies on side lookups only (GitLab
approvals and fork/pipeline project lookups; GitHub runs, reviews and fork repo lookup), while keeping rate
limits, 5xx and network faults as errors. A refused fork leaves `source_project.path` empty and
`can_delete_source_branch` false; refused approvals leave no approvals; refused runs leave the pipeline unset.
Only the merge request itself can fail the read.

Rejected: swallowing every error on side calls, which would hide a broken link or a 500 and make "Delete
the branch" disappear at random.

Held by: `optional` (`crates/core/src/forge/http.rs`), `GitLab::full`, `GitLab::project_of`, `GitHub::full`.
Test: `a_refused_side_question_leaves_a_request_readable` (`crates/core/src/forge/tests.rs`).
To look at: `optional` checks the status prefix of `Error::Other`; a provider message starting with 403/404
without an HTTP status is not expected there because `http::error` only formats non-2xx replies, and 403
rate limits return "Rate limited; ..." before `http::error`.

## Seen ticks stamp the file per comparison once the diff lands

Ticking a file as seen in Changes kept only `(added, removed)` line counts across all three comparisons and
ticked on click before the diff loaded. Same-line-count edits kept the tick, binary and Last-turn files had
`None == None` forever, and ticking in Last turn ticked Base too.

Seen marks now live under `changes.seen` keyed by `(workspace, session, comparison)` and store a `Stamp`:
disk `(len, mtime)` from a new read `Call::FileStamps` (protocol level 2) for Base and Uncommitted, the
`(start, end)` revisions for Last turn, and line counts only as fallback when talking to an older host.
`Pane` emits `Landed` when a diff actually parses and shows, and `Changes::pick` ticks only once it lands
(and only when the diff holds content, not an error).

Rejected: hashing file bytes on every status refresh (too heavy on large binaries); reusing the old `ui_state`
key (old line counts cannot compare with file stamps, so existing ticks reset once cleanly).

Held by: `Changes::stamp_of`, `Changes::seen_landed` (`crates/app/src/sessions/changes/opened.rs`),
`files::stamps` (`crates/kernel/src/calls/files.rs`).
Test: `seen_ticks_follow_each_comparison_and_clear_when_a_file_changes` (`crates/app/tests/person/diffs.rs`).
To look at: opening a file from the Mission panel (`Want::File`) passes `mark: false` to keep the existing
panel behavior where clicking a file there leaves it unticked until ticked or opened inside Changes; also
coarse filesystem mtime could tie on a same-byte-length edit made in the same tick.

## GitHub filtered lists search on the server and tell when cut

On a GitHub repository with more than 50 open pull requests, Mine, Review requested and Assigned filtered the
50 most recently updated PRs locally with case-sensitive login equality, silently dropping older matches from
Merge requests and Home.

`GitHub::mrs` now queries GraphQL `search(type: ISSUE, first: 50)` with `repo:`, `is:pr`, `is:open` and
`author:` / `user-review-requested:` / `assignee:` for those three views, compares GitHub logins without
ASCII case everywhere, and `MrList` shows "The 50 changed last" in the footer whenever any repo hits the 50
item cap (`forge::LIST`).

Rejected: paging every open PR client-side (slow and burns quota) or changing the wire type to a wrapper
struct (would break older hosts).

Held by: `GitHub::mrs` (`crates/core/src/forge/github.rs`), `MrList::collect_mrs`
(`crates/app/src/forge/mr_list.rs`).
Tests: `github_filtered_lists_use_search_and_match_logins_without_case` (`crates/core/src/forge/tests.rs`),
`a_busy_github_repository_finds_my_requests_and_tells_when_the_list_is_cut` (`crates/app/tests/person/reviews.rs`).
To look at: GitHub search has a 30 req/min limit (Home already paces via its 20 s / 60 s poll) and can lag a
few seconds behind a newly created PR.

## Bulk History actions skip unreachable missions and act one by one

Bulk deleting archived missions or removing their worktrees in History aborted completely with one toast if
any listed mission sat on a disconnected machine or an unopened remote workspace; deleting a batch also sent
all ids in one call so one blocked mission stopped the rest.

`archive::bulk::partition` now splits reachable missions from unreachable ones, proceeds with those at hand,
and lists skipped ones with their reason inside both the delete and worktree-removal sheets. `Delete::confirm`
deletes one mission id at a time and reports per-mission failures without aborting the remaining ones.

Rejected: changing `EditSession::Delete` on the wire to return per-id results, which would break older hosts.

Held by: `partition` (`crates/app/src/sessions/archive/bulk.rs`), `Delete::confirm`
(`crates/app/src/sessions/delete.rs`).
Test: `bulk_history_acts_on_reachable_missions_when_a_machine_is_away` (`crates/app/tests/person/past.rs`).
To look at: sequential deletes take the session lock per mission; if a window closes mid-batch, remaining
missions stay untouched.

## Usage merges each machine as it answers

Opening Usage waited for all machines before drawing anything, so one slow machine held local spending at
"Counting…". `UsageView::reload` now drains `FuturesUnordered` and re-merges on each reply, filling pending
remotes from their saved copy with a `counting` note so no machine is counted twice. Rejected: a timeout
(still blocks local numbers) or remote price sync (left out). Held by: `UsageView::reload`, `combine_reports`
(`crates/app/src/usage/view.rs`). Test: `a_slow_machine_does_not_hold_back_local_usage_or_double_count_cache`.
To look at: a single selected slow remote with a saved copy waits for its reply before drawing.

## Small ones

- Relay accept loop (`crates/server/src/main.rs`): log `listener.accept()` errors, sleep 100 ms and continue
  instead of exiting `main` and dropping every relayed connection; allowlist locking stays as it was.
  To look at: no automated test covers the live TLS accept loop on port 443.
- Comparison ref scope (`crates/app/src/sessions/changed.rs`): `Changed::follow` takes `chosen: bool` so
  Changes reads `Repo::compare` while `Mission::Facts` always compares against `member.base_ref()`, watched by
  `a_comparison_chosen_in_changes_leaves_the_mission_alone` (`crates/app/tests/person/diffs.rs`).
- Sequential mission delete (`sessions/delete.rs`): stop on cancel and name remaining missions; tested by
  `deleting_many_missions_keeps_drafts_of_the_gone_when_one_fails` (`person/past.rs`).
- Worktree removal (`settings/worktrees/remove.rs`, `remove/view.rs`): keep sheet open while reading, errored
  or any row `stays()`, hold `Remove…` during read, scope lookups by `tree.scope`;
  `worktree_removal_sheet_stays_open_for_blocked_and_ticked_trees` (`person/trees.rs`).
- File tree (`core/src/git/files.rs`): skip unreadable subdirs/entries, fail only on unreadable root;
  `an_unreadable_subdirectory_does_not_abort_the_tree`. To look at: Unix test skips under root.
- Git log (`core/src/git/log.rs`, `runner.rs`, `history/log/view.rs`): flush every 200 ms via `Opts::tick` and
  on error, keep rows under a banner, uncap cancellable log time, filter hashes before row cap;
  `slow_log_streams_by_time_and_keeps_rows_before_an_error`, `hash_search_finds_commits_past_the_row_cap`.
- Git pull (`core/src/git/pull.rs`, `status.rs`): error on unfinished op, detached HEAD, gone upstream or
  `rev-list` failure without changing `PullResult` (0.11.3 compat);
  `pull_all_counts_only_updated_repositories_and_says_why_others_stayed` (`person/repos.rs`).
- Package scripts (`core/src/processes/scripts.rs`, `app/src/processes/form.rs`): skip bad `package.json` and
  keep `Add a check` in all branches; `a_broken_package_json_keeps_check_suggestions_and_manual_add`.
