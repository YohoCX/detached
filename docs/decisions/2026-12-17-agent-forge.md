# Agent forge access through detached_read and detached_act

2026-12-17, decided with the owner.

- **Same reach as the MRs and Pipelines screens:** Agents read merge requests (details, approvals,
  labels, conflicts, review threads, pipelines, paged diff), forge issues, and CI pipelines with
  jobs and ANSI-stripped job logs through `detached_read`, and perform forge writes through one
  `forge` action on `detached_act`.
- **No tokens in agent hands:** All API calls run inside Detached using the configured forge
  accounts and token store, so "fix the review" and "fix red CI" work without `gh`/`glab` or
  exposing credentials to the agent process.
- **Confirmation and scope rules:**
  - Reads are free (subject to existing session repo and MR scope).
  - `open_mr`, `comment`, `reply`, `resolve`, `unresolve`, `retry_job`, `cancel_pipeline`, and
    `run_pipeline` confirm unless the chat is in Auto or Full mode. `open_mr` never pushes: the
    branch must already be pushed.
  - `approve` and `merge` always wait for the owner in every mode, including Auto and Full.
    `merge` squashes and deletes the source branch when the request itself asks for it on the server, as
    the owner's merge of it does; else it uses the repo's default merge method and deletes the branch only
    if the owner's setting (`forge.deleteSourceBranch`) enables it. The card names both.
  - Confirmation cards name the op, the MR or pipeline, and show the body for comments and replies.
  - Council participants and untrusted/verifier roles never receive `forge` in `tools/list` and are
    refused if they call it.

Rejected: passing forge tokens or `gh`/`glab` wrappers to agents; letting `open_mr` push local
branches implicitly; letting Auto or Full mode auto-approve or auto-merge MRs; letting agents
choose branch deletion on merge.
