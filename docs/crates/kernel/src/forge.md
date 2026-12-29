---
checked: 2026-12-23
covers:
  - crates/kernel/src/forge.rs
  - crates/kernel/src/calls/forge.rs
  - crates/app/src/forge
---
# Forge resources and calls

## Purpose

The MR, pipeline and job-log views read and edit forge data through scoped resources and typed
calls, resolved with the serving kernel's repos and accounts. The Events page uses the same
calls for failed jobs and their logs.

## Public API

- `mrs`, `current_mr`, `mr`, `pipelines`, `pipeline_hosts`, `jobs` — named resources keyed by
  scope, repo and arguments; `loaded_pipelines(cx, repo)` and `loaded_jobs` peek without loading.
- `setup_problem(hosts)` — why MRs cannot load (no MR remote, no forge, no or ambiguous account).
- `Scope::forge_read` — a `ForgeRead` query; `pipeline_jobs` and `job_log` wrap two of them.
- `Scope::create_mr`, `edit_forge` (`ForgeEdit`: review, run, pipeline or job action) — writes.
- `Scope::mr_comparison(cx, repo, mr, fetch_missing)` — checks objects, fetches if missing, compares.

## Flow

1. A view holds an `Interest` in a resource; the call runs on the scope's serving kernel, which
   resolves the forge and account.
2. Policies: the MR list polls every 60 s, the branch MR every 5 min and on `Fetched`; MR details
   and pipelines poll every 5 s while checking or while a pipeline is pending or running, else
   every 60 s; `jobs` takes whether its pipeline is active and polls every 5 s while active, else
   only on refresh. Reopening a kept MR page refreshes its detail. Polls pause while the window is
   hidden.
3. A job log polls with the last accepted byte offset, drains pages marked `more`, and resumes
   that offset after a reconnect. GitHub serves the log only after the job ends; steps show meanwhile.
4. `mr_comparison` asks `NeedsMrFetch`; if objects are missing, `Call::FetchMr` runs a `Fetch !<n>`
   Activity op on the serving kernel, then `Comparison` reads that checkout's history.
5. Create and review writes publish `On::Mrs`, other edits `On::Pipelines`, across interested
   checkouts of the repo family.
6. GitLab approve uses the head SHA shown and line comments carry the base, start and head of the
   displayed diff. On GitHub, Submit review, Approve and Request changes all send one review with
   its verdict, summary and waiting inline comments (on the comments' commit even after a push).
   Queued comments survive closing and reopening the MR page and clear only after the server accepts.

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
- `crates/app/tests/person/pipelines.rs`: runs, jobs and their logs, here and on another machine.
- `crates/app/tests/person/reviews.rs`: what is done with an MR, `what_another_pushed_is_fetched_to_be_read`.
- `crates/core/src/forge/tests.rs`: stale creation form, log paging and UTF-8 splits.
- Run: `cargo test -p detached-kernel forge`, `make ui-test t=forge`.
