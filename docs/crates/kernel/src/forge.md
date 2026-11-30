---
covers:
  - crates/kernel/src/forge.rs
  - crates/kernel/src/calls/forge.rs
  - crates/app/src/forge
---
# crates/kernel/src/forge.rs

## Purpose

The MR and pipeline views use scoped resources and typed calls to read forge data with the
workspace's repository and account configuration. The CI event popover uses the same calls for
failed jobs and their logs.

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

## Flow

1. A view attaches an interest to a resource keyed by machine, workspace, repo and query arguments.
   The dispatcher resolves the forge and its account in the owning kernel.
2. The MR list polls every 60 seconds. Branch and MR pipelines poll every five seconds while
   active. Expanded pipelines refresh their jobs after a successful list reload. MR details reload
   on refresh, a changed MR remote or a fresh connection.
3. For a job log, the view passes the last accepted byte cursor on each poll. It drains pages the
   host marks as available, polls again while the job is active and resumes that cursor after
   reconnecting. GitHub serves final log text after completion, with steps available meanwhile.
4. The MR comparison and comment hunks resolve against the workspace's Git history. Browser links
   open on the client.

## Gotchas

- Log text is decoded separately from its byte cursor. A page ends before a split UTF-8 character,
  and replacement characters from invalid bytes do not move the cursor.
- Job documents saved before the optional pipeline ID still load their trace. Documents with
  a pipeline ID can also reload job status, steps and the browser link.
- A host MR comparison needs the relevant Git objects on the host. Host fetching and forge
  writes are handled by RM12.

## Tests

`crates/kernel/src/forge.rs` compares the MR list, detail, threads, pipeline, jobs and log across
local and loopback scopes. `crates/app/tests/forge.rs` opens host forge views without a client
account and follows a running log across reconnect. `crates/core/src/forge/tests.rs` checks
page boundaries, byte offsets and UTF-8.
