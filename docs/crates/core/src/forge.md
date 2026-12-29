---
checked: 2026-12-09
covers:
  - crates/core/src/forge
---
# core::forge

## Purpose
Blocking clients for GitLab (gitlab.com, self-hosted) and GitHub (github.com, Enterprise) behind
the `Forge` trait, and the mapping from a repo's remotes to a forge project and account. Callers:
`core::api` (the kernel's forge resources and calls, [kernel forge.md](../../kernel/src/forge.md)),
Council runs (`get_mr`, `mr_threads`, `get_issue`, `head_ref`, `mr_remote`), session acceptance
(`push_source`, `create_mr_from`, `mr_action_on`) and Accounts (`verify`). It writes to the forge
only; an MR's commits come local through `git::remotes::fetch_mr` ([git.md](git.md)).

## Public API
- `Forge`: `mrs`, `find_mr`, `mr`, `threads`, `issue`, `act(MrAction)`, `default_branch`,
  `create`, `pipelines`, `mr_pipelines`, `jobs`, `pipeline_action`, `job_action`, `job_log`, `workflows`, `run`.
- `verify(provider, base_url, token)`: `GET /user` → `VerifyResult`; `api_base`; `blob_allowed`.
- `forge_hosts(repo)`: each remote host with its account and the MR remote; `commit_url`.
- `list_mrs`, `current_mr`, `get_mr`, `mr_threads`, `get_issue`, `mr_action`, `new_mr`,
  `create_mr`; crate `mr_action_on` and `create_mr_from` refuse a changed project or form.
- `head_ref(mr)`: `refs/pull/<n>/head` or `refs/merge-requests/<n>/head`; `mr_remote(repo)`.
- `list_pipelines(repo, all, branch)`, `mr_pipelines`, `pipeline_jobs`, `pipeline_action`, `job_action`,
  `job_log`, `job_log_page`, `workflows`, `run_pipeline`.
- Crate `sessions_for_mr` (sessions whose member branch is the MR's source) and `push_source`.
- `Cache` (`AppState.forge`): merged MRs, rate limits per API base, GitHub ETags, the
  bases that do not answer.

## Flow
1. `project::remotes` reads `git remote -v`; an ssh host goes through `ssh -G`, and
   `ssh.github.com` counts as `github.com` (`project.rs:70`).
2. Account per remote: the repo's chosen forge account for the host, else the only one that fits,
   else the repo's git-credential account among several; several and none chosen is ambiguous.
3. `Remote::project` strips the account base URL's sub-path (https only) and `.git`.
4. The MR remote is the saved one while it exists, else `origin`, else the only remote.
5. A branch is pushed (`places`, `project.rs`) to the remote git's settings choose, under its own
   name or the one a push refspec gives; a branch it follows is never pushed into. Without such a
   remote it goes to the MR remote. Requests, `check_pushed` and Push ask only this. Reads (MR and
   pipeline lookups) take the followed branch of that remote while nothing is under the own name;
   MR lookups need it on the MR project's host.
6. `open` reads the token from the token store and builds `http::Api`, then `GitHub` or `GitLab`.
7. `Api::call` refuses while the API base is rate-limited. 429, or 403 with no remaining quota or
   a `Retry-After`, sets until when: `retry-after`, a reset header, else 60 s (`http.rs:65`).
8. After a read (a GET or a GraphQL query) that timed out while nothing else was answered, a base
   gets no read for `QUIET` (60 s): reads fail at once and say when they go on. Writes go through,
   and any answer ends it. GitHub GETs with a cached ETag send `If-None-Match`; a 304 reuses the
   saved reply. Job-log downloads bypass this cache. A fresh 200 without an ETag clears the previous
   entry.
9. No redirect is followed: it would carry the token. A GitHub job log's redirect to an https
   blob (loopback in tests) is fetched once without the token.
10. Lists follow up to 50 pages: GitHub's `Link: rel="next"` only on the same API base, GitLab's
    `X-Next-Page`.
11. MR lists are one GraphQL request (50, newest update first); GitLab falls back to REST, two
    requests per MR, eight at a time. GitHub uses GraphQL `search` for Mine, Review and Assigned.
12. `get_mr` serves merged MRs from `Cache`; `mr_action_on` drops the entry after the action.
13. Branch pipelines come from the source project by branch name (empty when the current branch has
    no upstream); a chosen branch asks the forge for that branch directly. Jobs, actions and logs go
    to the project the pipeline names (`forge_for`: a remote naming it, else one on its host).
14. `chunk` cuts a log at `limit` and never inside a UTF-8 character; an unfinished log keeps a
    split trailing character for the next call (`mod.rs:560`).

## Gotchas
- Requests time out after 10 s; a log after 10 s to connect or answer and 120 s per read.
- Rate limits apply to every account on the same API base. The GitHub response cache keys by
  account and URL and evicts least recently used replies at 256 entries or 16 MiB.
- `ssh -G` gets three seconds per ssh remote on each `project::remotes` call. Failed or timed-out
  lookups keep the hostname from the remote URL.
- GitLab's GraphQL list leaves description, SHAs, labels and reviewers empty; `get_mr` is full.
- GitLab picks `auto_merge` from 17.11 by `/version`, `merge_when_pipeline_succeeds` before.
- GitHub serves a job log only once the job completed; GitLab's is complete when the job is not
  active or canceling.
- GitLab submits Request changes through GraphQL. GitHub lacks Unapprove and single-job
  cancel or play. GitLab returns an empty workflows list.
- GitHub's merge deletes the source branch through the API only with push access there and while
  it is still at the merged SHA; auto-merge with branch deletion is refused.
- A missing scope is named only from the provider's signal (GitHub's accepted vs granted scopes,
  GitLab's `insufficient_scope`); otherwise status and message.

## Tests
- `crates/core/src/forge/tests.rs`, against a local `TcpListener` stub: `gitlab_list_falls_back_to_rest_on_a_graphql_error`,
  `merged_and_closed_mrs_are_fetched_once_open_ones_every_time`,
  `redirects_are_refused_except_the_https_or_loopback_log_blob`,
  `rate_limits_back_off_until_the_reset`, `github_polling_sends_if_none_match`,
  `scopes_are_named_only_from_the_providers_signal`,
  `github_fork_branch_delete_goes_to_the_source_project_unless_the_ref_moved`,
  `branch_pipelines_come_from_the_source_project_and_actions_use_the_pipelines_project`,
  `log_chunks_keep_a_split_utf8_sequence_for_the_next_call`,
  `account_order_with_ambiguous_and_unknown_hosts`, `remote_urls_resolve_ssh_aliases_and_strip_the_base_sub_path`,
  `session_mr_search_matches_the_upstream_branch_and_fork`.
- The UI tests use `crates/forge-fake`; see [kernel forge.md](../../kernel/src/forge.md).
- `etags_evict_the_least_recently_used_reply_by_bytes`,
  `github_drops_stale_etag_when_the_next_response_has_none`,
  `gitlab_request_changes_reports_graphql_errors` and
  `github_submits_one_pinned_review_with_inline_comments` cover eviction and review writes.
- Run: `cargo test -p detached-core forge`.
