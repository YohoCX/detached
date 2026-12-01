---
covers:
  - crates/kernel/src/forge.rs
  - crates/kernel/src/calls/forge.rs
  - crates/app/src/forge
  - crates/app/src/shell/popups/event_popover.rs
---
# crates/kernel/src/forge.rs

## Purpose

The MR and pipeline views use scoped resources and typed calls to read and edit forge data with
the workspace's repository and account configuration. The CI event popover uses the same calls
for failed jobs and their logs.

## Public API

- `mrs(cx, scope, repo, filter)` returns the filtered list or a setup message.
- `current_mr(cx, scope, repo, branch)` tracks the branch and upstream's MR.
- `mr(cx, scope, repo, number)` loads the detail and discussion together.
- `pipelines(cx, scope, repo, mr, all)` loads branch, all-branch or MR pipelines.
- `loaded_pipelines(cx, repo)` looks up the current scope's branch pipelines.
- `pipeline_hosts(cx, scope, repo)` loads setup and GitHub capability information.
- `jobs(cx, scope, repo, project, pipeline)` loads a pipeline's stages and jobs.
- `Scope::forge_read` dispatches a typed forge query on the workspace's owner.
- `Scope::pipeline_jobs` and `Scope::job_log` read job metadata and trace pages.
- `Scope::create_mr` submits the title, description and target from a form loaded by the owner.
- `Scope::edit_forge` sends MR reviews and other MR edits, starts pipelines, and changes pipelines
  and jobs.
- `Scope::mr_comparison` checks the comparison refs and can fetch missing objects on the owner.

## Flow

1. A view attaches an interest to a resource keyed by machine, workspace, repo and query arguments.
   The dispatcher resolves the forge and its account in the owning kernel.
2. The MR list polls every 60 seconds. Branch and MR pipelines poll every five seconds while
   active. Expanded pipelines refresh their jobs after a successful list reload. MR details reload
   on refresh, a changed MR remote or a fresh connection.
3. For a job log, the view passes the last accepted byte cursor on each poll. It drains pages the
   host marks as available, polls again while the job is active and resumes that cursor after
   reconnecting. GitHub serves final log text after completion, with steps available meanwhile.
4. The first MR comparison checks for the Git objects on the workspace's owner. When needed, a
   named fetch resolves the MR remote and refs there and reports progress through scoped Activity.
   Comparisons and comment hunks use that checkout's Git history. The MR page shows a short reason
   if fetching fails and logs the full diagnostic in Events.
5. MR and pipeline writes invalidate their scoped resources. The client shows the outcome in
   status feedback and keeps failures as notices in Events. The CI event popover can open the
   failed job or pipeline URL in the client's browser.

## Gotchas

- Log text is decoded separately from its byte cursor. A page ends before a split UTF-8 character,
  and replacement characters from invalid bytes do not move the cursor.
- Job documents saved before the optional pipeline ID still load their trace. Documents with
  a pipeline ID can also reload job status, steps and the browser link.
- Creation checks that the source branch and projects still match the form. Reviews and fetches
  verify the MR's project. Read-only archived MRs compare the objects already present.
- An action whose acknowledgment is lost reports an unknown outcome. Reconnect reloads forge
  resources while leaving the action for the user to reconcile with the refreshed state.

## Tests

`crates/kernel/src/forge.rs` compares local and loopback reads, checks refresh after a host
review, and verifies that a host MR fetch gets the missing objects without moving refs.
`crates/app/tests/forge.rs` covers loopback creation, approval, pipeline dispatch and cancellation,
job retry, fetch error feedback, and job-log reconnect without a client forge account.
`crates/app/tests/popups.rs` checks the CI failure log and browser link.
`crates/core/src/forge/tests.rs` checks stale creation forms and log paging.
