---
checked: 2026-12-09
covers:
  - crates/kernel/src/forge.rs
  - crates/kernel/src/calls/forge.rs
  - crates/app/src/forge
  - crates/app/src/shell/popups/event_popover.rs
---
# Forge resources and calls

## Purpose

The MR, pipeline and job-log views read and edit forge data through scoped resources and typed
calls, resolved with the serving kernel's repos and accounts. The CI event popover uses the same
calls for failed jobs and their logs.

## Public API

- `mrs`, `current_mr`, `mr`, `pipelines`, `pipeline_hosts`, `jobs` — named resources keyed by
  scope, repo and arguments; `loaded_pipelines(cx, repo)` finds the current scope's branch list.
- `setup_problem(hosts)` — why MRs cannot load (no MR remote, no forge, no or ambiguous account).
- `Scope::forge_read` — a `ForgeRead` query; `pipeline_jobs` and `job_log` wrap two of them.
- `Scope::create_mr`, `edit_forge` (`ForgeEdit`: review, run, pipeline or job action) — writes.
- `Scope::mr_comparison(cx, repo, mr, fetch_missing)` — checks objects, fetches if missing, compares.

## Flow

1. A view holds an `Interest` in a resource; the call runs on the scope's serving kernel, which
   resolves the forge and account.
2. Policies: the MR list polls every 60 s; pipelines every 5 s while one is pending or running;
   details and jobs reload on refresh or their `On` events (`MrRemote`, `Mrs`, `Pipelines`, `Head`;
   the branch MR also on `Fetched`). Polls pause while the window is hidden.
3. A job log polls with the last accepted byte offset, drains pages marked `more`, and resumes
   that offset after a reconnect. GitHub serves the log only after the job ends; steps show meanwhile.
4. `mr_comparison` asks `NeedsMrFetch`; if objects are missing, `Call::FetchMr` runs a `Fetch !<n>`
   Activity op on the serving kernel, then `Comparison` reads that checkout's history.
5. Create and review writes publish `On::Mrs`, other edits `On::Pipelines`, to the scope.
6. Approve uses the head SHA shown to the reviewer. GitLab line comments carry the base, start
   and head of the displayed diff. GitHub lets the reviewer queue inline comments for that head
   and submit them together. Queued comments survive closing and reopening the MR page.

## Gotchas

- Log text is decoded apart from its byte offset: a page ends before a split UTF-8 character, and
  replacement characters do not move the offset.
- A job document's `pipeline` is optional; without it only the trace loads (no status or steps).
- Creation refuses if the source branch or projects no longer match the form; an MR fetch
  refuses if the MR's target project changed.
- The MR fetch outlives the tab that started it.
- A lost acknowledgment is an unknown outcome; the refreshed resources show what happened.
- After an uncertain GitHub review submission the reviewer can check the PR before explicitly
  deciding what to do with the draft.

## Tests

- `crates/kernel/src/forge.rs`: poll policies, `forge_reads_match_on_loopback_and_fetch_refreshes_the_branch_mr`,
  `mr_comparison_fetches_missing_objects_on_the_host`.
- `crates/app/tests/forge.rs`: pipelines, jobs, logs, MR actions, `a_head_missing_here_is_fetched_and_its_failure_shows`,
  `loopback_forge_routes_actions_and_resumes_a_live_job_log`.
- `crates/app/tests/popups.rs`: `event_popover_anchors_to_ci_failure_and_council_finding`.
- `draft_close_and_reopen` and `gitlab_reviewer_can_request_changes_without_posting_a_note`
  exercise the review actions through the MR page.
- `crates/core/src/forge/tests.rs`: stale creation form, log paging and UTF-8 splits.
- Run: `cargo test -p detached-kernel forge`, `make ui-test t=forge`.
