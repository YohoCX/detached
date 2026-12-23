# Cookbook

Recipes for Detached's host tools; how to conduct a mission is in `{ playbook(name: "conductor") }`. A `graphql` block is a `detached_read` query; a `json` block is
`detached_act`'s arguments. Replace `<...>` with values from an earlier answer. Repo paths are absolute; take them from the first recipe. `repo` may be omitted in single-repo
chats for `proc`, `define`, `gate`, `watch`, `council`, `forge` and `work`, and must be given when a session
has multiple repos. An action your session lacks is refused by name.
In Auto or Full routine actions run at once; Ask, Edits and Plan confirm them. What is on the owner's
short list asks in every mode, unless the owner set it to "Do it".

## Look around

### List my repos and which have uncommitted changes
```graphql
{ workspace { current { path } repos { name path branch ahead behind status { changed staged conflicted } } available { name path } awaitingRepos { repo path state error } nextStep } }
```
`changed` counts every changed file; `ahead`/`behind` are against the upstream. A repo outside
your scope is not listed.

### See the changed files of one repo
```graphql
{ repo(path: "<repo path>") { status { files(limit: 50) { path kind } } } }
```
`kind` is ADDED, MODIFIED, DELETED, RENAMED, CONFLICTED or UNTRACKED. `null` means not in scope.

### Read recent commits, a diff or a search at a revision
```graphql
{ repo(path: "<repo path>") { log(range: "main..HEAD", limit: 20) { sha author subject } } }
```
```graphql
{ repo(path: "<repo path>") { diff(base: "main", head: "HEAD", path: "src") } }
```
```graphql
{ repo(path: "<repo path>") { search(pattern: "fn main", rev: "HEAD", limit: 20) { path line text } } }
```
These examples read commits. Use WORKTREE for uncommitted and new files.
An empty search list means no matches in the chosen source.
```graphql
{ repo(path: "<checkout path>") { search(source: WORKTREE, pattern: "fn main") { path line text source revision } diffRead(source: WORKTREE, base: "HEAD") { text source revision } } }
```
Before attaching, search a main repository from `workspace.available` with the explicit read-only field:
```graphql
{ availableSearch(path: "<main repository path>", pattern: "fn main", source: WORKTREE, limit: 20) { path line text source revision } }
```

### List open merge requests
```graphql
{ repo(path: "<repo path>") { mrs(state: OPENED) { id title author url } } }
```
`null` with an error means the forge list did not load; retry later.

### Answer an MR's review threads
Read the MR's description, approvals, unresolved review threads, and (if needed) its paged diff:
```graphql
{ repo(path: "<repo path>") { mr(number: 1) { title description sourceBranch targetBranch draft mergeable conflicts approvals { by required } labels threads { id resolved path line notes { author body created } } } } }
```
After fixing the code, reply to a thread and mark it resolved:
```json
{"action": "forge", "args": {"op": "reply", "repo": "<repo path>", "mr": 1, "thread": "<thread id>", "body": "Fixed in the latest commit."}}
```
```json
{"action": "forge", "args": {"op": "resolve", "repo": "<repo path>", "mr": 1, "thread": "<thread id>"}}
```
Other `forge` ops: `open_mr` (the branch must be pushed first), `comment` (`mr` or `issue`),
`unresolve`, `approve` and `merge`. All confirm unless Auto or Full; `approve`, `merge` and a job or
workflow named as a deploy are on the owner's list. `retry_job` needs the `pipeline` the job is in. Read a forge issue with `{ repo(path: "<repo path>") { issue(number: 1) { title body state labels comments { author body created } } } }`.

### Fix a failed pipeline from its job log
Read the current branch's pipelines (or `pipelines(all: true)`) with jobs and failed jobs' ANSI-stripped log tail:
```graphql
{ repo(path: "<repo path>") { pipelines { id status ref sha url created jobs { id name stage status duration log } } } }
```
By default `log` returns the last 200 lines of failed jobs and `null` for others; pass `log(tail: 500)` or `log(page: 1)` for more. After fixing or for a flake, retry the job (or `cancel_pipeline` / `run_pipeline`) and watch for completion:
```json
{"action": "forge", "args": {"op": "retry_job", "repo": "<repo path>", "job": 42}}
```
```json
{"action": "watch", "args": {"repo": "<repo path>"}}
```

### Find the doc for a module
```graphql
{ repo(path: "<repo path>") { docs(query: "inbox wake") { path heading line text stale } } }
```
Up to two hits from docs/INDEX.md and plans and decisions. A nonempty `stale` lists commits to the
covered files newer than the doc: check the code before trusting it.

### Find and read skills across the session's sources
```graphql
{ skills(query: "database") { name source plugin description body files } }
```
Omit `query` to list every active skill; read any listed file with `file(path: "<relative path>")`.

### List the skills a repo loads
```graphql
{ repo(path: "<repo path>") { skills { name source plugin description path } } }
```

### See the other agent sessions
```graphql
{ sessions { id provider model title state repo { name } } }
```
`state` is IDLE, RUNNING, WAITING (asks the owner) or ENDED.

### Who can work and what is left
```graphql
{ agents { provider name ready why models { id label efforts } limits { name left resets of } } }
```

### Check token usage and spend
```graphql
{ usage(period: DAYS_7, groupBy: PROVIDER) { totals { turns inputTokens outputTokens cacheReadTokens cacheWriteTokens totalTokens durationMs reportedCostUsd estimatedCostUsd limitShare { window percent } } rows { key label totals { turns totalTokens reportedCostUsd estimatedCostUsd } } } }
```
`period` is `TODAY`, `DAYS_7`, `DAYS_30` or `ALL`; `groupBy` is `PROVIDER`, `MODEL`, `REPO`, `KIND`, `SESSION`, `MISSION` or `DAY`.

### Get the schema or a playbook
```graphql
{ schema }
```
```graphql
{ playbooks { name source plugin title } }
```
```graphql
{ playbook(name: "cookbook") }
```
Playbooks: `conductor`, `work`, `brainstorm`, `plan-review`, `loop`, `cookbook`, plus enabled plugin
playbooks named `<plugin-id>:<name>`. Add `repo: "<checkout path>"` for the repo's accepted override.

## Processes and checks

### Start the dev server and wait until it is ready
```graphql
{ repo(path: "<repo path>") { processes { name command agents state ready exitCode } } }
```
```json
{"action": "proc", "args": {"op": "start", "repo": "<repo path>", "name": "dev"}}
```
```json
{"action": "watch", "args": {"repo": "<repo path>", "process": "dev"}}
```
Only a process whose `agents` is START can be started, stopped or restarted (`op`: `start`,
`stop`, `restart`); stopping one that your mission did not start asks the owner. It belongs to
Detached, so it outlives a restart of your chat: run servers and long builds this way. `watch` puts one message in your inbox once it is ready, exits or fails.

### Define a process to run
```json
{"action": "define", "args": {"repo": "<repo path>", "name": "dev", "command": "npm run dev", "ready": "listening on"}}
```
Creates or replaces the definition `name`; `folder` (relative to the repo) and `profile` (an env
profile) are optional. A new one has agents START, so `proc` starts it next, unless the repo shares
its processes and the owner has to accept it first. The owner confirms it unless you are in Auto or
Full mode; a `profile` waits for the owner in every mode, as it gives the process secrets.
A process its owner set to OFF or READ is refused.

### Read a process's log
```graphql
{ repo(path: "<repo path>") { processes { name state log(last: 200) } } }
```
`log` is null with an error where `agents` is OFF; 100 lines by default.

### Run the repo's check and read the failure
```json
{"action": "gate", "args": {"repo": "<checkout path>"}}
```
Waits for the `check` process and returns `passed`, `exitCode`, `summary` and `logQuery`. Run
`logQuery` for the full log; pass `nextOffset` back to read on:
```graphql
{ repo(path: "<checkout path>") { gateLog(id: "<log id>", offset: 0) { text nextOffset } } }
```
Needs a trusted checkout in your scope, a `check` with agents START, and a running turn; one at a time.

### Hear when CI ends
```json
{"action": "watch", "args": {"repo": "<repo path>"}}
```
One inbox message when the branch's next pipeline ends; pass `"pipeline": "<id>"` for a given one.

## Other sessions

### Ask another session in my group
```graphql
{ group { id title state repo { name } } }
```
```json
{"action": "send", "args": {"to": "<session id>", "text": "Which port does the API listen on?"}}
```
`group` is empty outside a group: the owner makes groups. Answer a message with `"reply_to": "<message id>"`.

### Read my inbox
```graphql
{ inbox { id from replyTo text report } }
```
This returns unread messages and marks the returned rows read. `inbox(all: true)` includes read
messages. `from` is a session ID or `detached` for a watch. `report: true` identifies a worker report.

For a large inbox or report, read a page and pass its last `cursor` as `after` on the next call.
```graphql
{ inboxPage(limit: 10) { id from text report complete cursor } }
```
Stop at an empty page. Append successive `text` parts with the same ID until `complete` is true.
Selecting `text` advances the saved read position. A metadata-only page leaves the messages unread.
Use `all: true` from the first page to include history and replay completed rows from the same cursor.

## Councils

A Council is several agents on one subject; when to call one and how to pick its arguments is in
the conductor playbook. The owner's setting decides whether it asks the owner first (unless you are
in Auto or Full mode), starts freely, or refuses; one blocked on unaccepted agent settings waits for
the owner in every mode. `intent` and `focus` are required.

### Get a review of my branch
```json
{"action": "council", "args": {"mode": "review", "repo": "<repo path>", "over": {"branch": {"branch": "<branch>", "base": "main"}}, "intent": "gate before the MR", "focus": "<what to look for>", "depth": "standard"}}
```
Other subjects: `{"mr": 7}` (review, gate, triage), `{"issue": 3}` (triage), `{"document":
"PLAN.md"}` (plan-review), `{"question": "..."}` (dialectic, brainstorm, self-check). Optional: `criteria`,
`paths`, `depth` (`quick`, `standard`, `deep`), `lenses`.

### Weigh a decision
```json
{"action": "council", "args": {"mode": "dialectic", "over": {"question": "Cache in memory or on disk?"}, "intent": "choose the cache for the index", "focus": "latency and memory at 100k files"}}
```

### Read a Council's result
The result arrives in your inbox when the run ends; read one run's findings (or filter by `repo`) only to act on them:
```graphql
{ councils(run: "<run id>") { run repo mode stage findings { id severity file line title verdict } } }
```

## Jira

### Read an issue, its transitions, or projects and issue types
```graphql
{ jiraIssue(key: "PROJ-123") { key summary status assignee description transitions { id name toStatus toCategory } } }
```
```graphql
{ jiraProjects { key name issueTypes } }
```

### Transition, comment, assign or create an issue
```json
{"action": "jira", "args": {"op": "transition", "key": "PROJ-123", "to": "In Progress"}}
```
```json
{"action": "jira", "args": {"op": "comment", "key": "PROJ-123", "body": "Opened MR !12."}}
```
```json
{"action": "jira", "args": {"op": "assign", "key": "PROJ-123", "assignee": "me"}}
```
```json
{"action": "jira", "args": {"op": "create", "project": "PROJ", "type": "Bug", "summary": "Fix timeout", "description": "Details in Markdown"}}
```
`to` matches a transition id, transition name or target status name (case-insensitive). `assignee` is `me` or `none`. Every `jira` op returns `key` and `status`, and asks the owner to confirm unless you are in Auto or Full mode.

## Session and mission (a named session's chat)

### List the workspace's repos to add
```json
{"action": "assemble", "args": {"repos": []}}
```

### Add a repo to this session as a worktree
```json
{"action": "assemble", "args": {"branch": "<session branch>", "repos": [{"repo": "<main checkout path>", "base": "origin/main"}]}}
```
The owner confirms first unless you are in Auto or Full mode. Answers each worktree's path, branch
and state; read them at once. Without `base` the branch starts from what the main checkout stands on.
For a repository already in the session the same call with `base` starts its branch again from there,
while the branch has no commits of its own and no uncommitted changes.

A mission's chat puts work on its list with `track` (below); `work` and `loop` are for a session's
other chats.

### Hand a self-contained task to a worker
```graphql
{ playbook(name: "work") }
```
```json
{"action": "work", "args": {"repo": "<session worktree path>", "brief": "Goal, allowed changes, expected result, check", "scope": {"items": 1, "files": 3, "repos": 1, "owner_decisions": 0, "fits_context": true}}}
```
The launch confirmation follows the Council setting and permission mode. Returns
the worker's id; its final report arrives in `inbox` with `report: true`.

### Run a multi-step plan
```graphql
{ playbook(name: "loop") }
```
```json
{"action": "loop", "args": {"repo": "<stage worktree path>", "branch": "<stage branch>", "steps": [{"item": "Add the parser", "check": "Its tests pass", "paths": ["src/parse.rs"]}]}}
```
Auto or Full skips the launch confirmation. Returns the plan id; progress and pauses
arrive as inbox reports.

### Retry a paused step
```json
{"action": "resume_loop", "args": {"plan": "<plan id>", "hint": "The fixture path moved to tests/data"}}
```
After a trust checkpoint the owner confirms; after a patience pause too, unless
you are in Auto or Full mode.

If the step is already done and committed on the stage branch, accept it instead of rerunning it:
```json
{"action": "resume_loop", "args": {"plan": "<plan id>", "commit": "<full SHA>", "hint": "Summary of the step"}}
```
Detached verifies the commit like a reported step (on the stage branch, after the step's start,
clean worktree, the check); if it passes the plan goes on, otherwise the pause stays with the reason.

### Stop a plan
```json
{"action": "stop_loop", "args": {"plan": "<plan id>"}}
```
Ends the running step and the plan, and frees its checkout for a new `loop` or `work`. Only a plan
of your own session; at once in Auto or Full mode, otherwise the owner confirms.

### Run the mission's list (mission conductor)
```json
{"action": "track", "args": {"items": [{"title": "Parse the new config key", "paths": ["src/config"], "check": "cargo test config"}, {"title": "Document it", "after": [-1], "paths": ["docs"]}], "decided": ["The key has no default"]}}
```
Without an `id` an item is a new task, and Detached starts it once it is ready; with one it changes
that task. `{"args": {}}` lists them.
```json
{"action": "track", "args": {"items": [{"id": 4, "note": "Use the parser in src/toml.rs"}, {"id": 5, "state": "waiting", "why": "Drop the old format? I would."}, {"id": 6, "before": 5}], "remove": [3]}}
```
A `note` reaches the running worker, answers what it asked or lets a stuck task go on.

### Name the mission (mission conductor)
```json
{"action": "name", "args": {"name": "Faster repo search"}}
```
Once the goal is agreed; refused after the owner named the session.

### Clean up worktrees and finish the session
```json
{"action": "finish_session", "args": {}}
```
Removes this session's managed worktrees through Detached and archives the session. Never remove
managed worktrees with `git worktree remove` or `rm`: call `finish_session` instead. Refuses if a
worktree has uncommitted, untracked or ignored files; pass `"force": true` to discard them (always
asks the owner first). Clean `finish_session` runs at once in Auto or Full mode; otherwise the owner
confirms.

### Finish the session (mission conductor)
```json
{"action": "finish", "args": {"goal": "Faster repo search", "result": "Index built on open; search 4x faster", "checks": "make check passes", "remaining": "Windows is untested"}}
```
When the work is done, propose the end. The owner's Finish work form opens with these fields and
waits for them in every mode, Auto and Full included, and when the owner works in another
workspace until it is opened; empty fields start from the mission's goal and
the open tasks. It answers `finished` once the owner confirms, or that the owner declined or cancelled; then stop,
as the owner's Finish ends this session. Where no desktop shows the form (a headless host) it
answers with an error: report your summary and leave finishing to the owner. Do not call it while work you started still runs.

## Limits

- Reads: one query, no mutations, fragments, variables, directives or introspection; at most 8
  deep; a result over 256 KB is refused whole, so select less or pass `limit`.
- Unknown fields, wrong or missing arguments and missing selections are refused by name.
- A field still loading after 10 s is null with an error naming it; ask again later.
- Scope: you see your session's repos alone; a Council participant sees its subject alone and
  cannot start a Council.
- Actions by session: a chat has `proc`, `define`, `gate`, `send`, `watch`, `council`, `jira`, `forge`; a named
  session's chat adds `assemble`, `work`, `loop`, `answer`, `resume_loop`, `stop_loop`, `finish_session`; a mission conductor has
  `track`, `name` and `finish` in place of `work` and `loop`; a worker has no `council`, `jira` or `forge`; Council participants and untrusted roles never get `forge` or `jira` (reports alone); the worker of a task or a plan step has `proc`, `report_step` and
  `ask_lead` alone, and no reads.
- No action but `track` commits, pushes, moves a ref or edits a file: do those with your own tools, within the
  owner's permission mode and your brief.
