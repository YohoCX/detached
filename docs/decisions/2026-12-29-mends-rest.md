# Watcher branch wakeups, global plugin schedules, and pipeline hooks

2026-12-29

## Only the checkout on a moved branch re-reads its git status

When a commit happened in one mission worktree, every sibling worktree and the main checkout shared `<common>/refs`
and re-read git status at once.

Decided: a loose ref change under `refs/heads/<name>` marks `Batch::repos` only for checkouts whose `HEAD` points
to that ref (or whose `HEAD` cannot be read). `Batch::refs` still records the ref for every sibling so subscribers
holding `On::Refs` or `On::Ref` (branch lists, mission ahead/behind comparisons) stay current. `packed-refs`,
`HEAD`, `index`, and remote refs wake as before. `State::move_head` also maps the local default branch to
`refs/remotes/origin/HEAD`, and `watch::run` dispatches batches whose only changes are in `Batch::refs`.

Why: avoids fanning out `git status` across ten worktrees on every commit while keeping branch lists and ahead/behind
counts right after a commit in `main`.

Rejected: rewriting all `On::Refs` subscribers to branch-specific keys or adding batch coalescing in invalidation,
which is broader than needed here.

Rule: `State::mark`, `State::move_head`, and `on_branch` in `crates/core/src/watch.rs`.
Tests: `a_linked_worktree_commit_marks_it_and_a_ref_moved_in_the_main_repo_marks_both` in
`crates/core/src/watch/tests.rs`, `a_commit_compares_its_own_mission_and_a_push_to_the_target_every_one` and
`a_commit_in_main_updates_other_missions_branches_and_behind_without_rereading_their_status` in
`crates/kernel/src/workset/tests.rs`.

To look at: `On::Refs` subscribers still wake across sibling worktrees on loose branch writes; a brand-new slash
branch folder under `refs/heads/` still emits `None` and wakes all checkouts once.

## Global plugin schedules stay in the first workspace

Global plugin schedules followed whichever local workspace happened to be in the front window, so switching to
another workspace or a remote host moved or broke where global schedules ran.

Decided: a schedule of a global plugin always uses the first workspace in Settings for both its working folder and
its activity/inbox scope. Background auto-fetch already covers remote-subscribed workspaces via `autofetch::open`.

Why: gives global schedules a predictable home in headless and multi-window setups without adding a new setting.

Rejected: adding a per-plugin workspace setting, or widening auto-fetch and settings invalidation to all configured
workspaces (which would fetch unused repositories all day).

Rule: `collect_schedules` and `trigger_schedule` in `crates/kernel/src/plugins.rs`.
Tests: `global_schedules_follow_workspace_changes_and_quit_waits_for_running_children` in
`crates/kernel/src/plugins/tests.rs`.

To look at: settings invalidation on open windows and unscoped process or council lookups were left as they are.

## Pipeline failure hooks prime on first load and read a clean bounded tail

Every app restart or first open of Pipelines fired `pipeline.failed` hooks for old already-failed runs and
downloaded up to 24 MiB of raw ANSI job logs per failed job.

Decided: the first pipeline list for a repository after startup records known failed pipelines in `fired_pipelines`
and fires nothing, gated by `Hooks::pipelines_primed` like `mr_primed`. A pipeline that was active on that first
load and fails later fires once. Failed job logs are fetched from the end with a suffix byte range (`bytes=-<limit>`,
capped at one 4 MiB page in `api::job_log_tail`, 64 KiB in hooks) and passed through `forge::strip_ansi` before
trimming to `LOG_TAIL_BYTES`.

Why: stops repeat alerts on restart and caps network and memory work per failure while still delivering the end of
large logs cleanly.

Rejected: persisting fired pipeline IDs to disk (unnecessary once primed in memory) or reading the first page from
offset 0 (which misses failures at the end of long logs).

Rule: `observe_pipelines` and `fetch_failed_jobs` in `crates/kernel/src/hooks/forge.rs`, `Api::log_range` in
`crates/core/src/forge/http.rs`, and `log::chunk_tail` in `crates/core/src/forge/log.rs`.
Tests: `pipeline_failure_fires_once_with_payload_routes_notice_and_inbox_and_logs` in
`crates/kernel/src/hooks/tests.rs`, `job_log_pages_send_bounded_ranges_on_gitlab_and_github` in
`crates/core/src/forge/tests.rs`.

To look at: `pipelines_primed` is keyed by repository path only, so opening a single-branch list first and later
switching to all branches can still fire once for an older failure on another branch; servers that ignore `Range`
fall back to streaming the body while keeping only the tail in memory.
