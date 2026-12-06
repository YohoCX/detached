---
checked: 2026-12-07
covers:
  - crates/core/src/playbooks.rs
  - crates/core/src/playbooks
---
# core::playbooks

## Purpose
Markdown instructions a session's conductor reads before proposing a way of working (`work`,
`brainstorm`, `plan-review`, `loop`), plus `cookbook`, recipes for every agent's host tools.
Served by the `playbook(name, repo)` query of `detached_read` (`crates/kernel/src/host/exec.rs`).

## Public API
- `load(name, repo: Option<(&AppState, &Path)>) -> Result<String>` — the playbook, with the
  scope-estimate guidance appended to all but `cookbook`; an unknown name is an error.

## Flow
1. Without a checkout, return the built-in embedded in the binary, so a session reads it before
   it has repositories.
2. With one, `RepoStore` looks for `<name>.md` locally (`<git common dir>/detached/local/playbooks/`)
   then shared (`<checkout>/.detached/playbooks/`), else the built-in.
3. Append the scope guidance: work items, files, repos, owner decisions and context fit, never time
   or usage, revised on the owner's corrections.

## Gotchas
- A shared override must be accepted in Settings › Sharing, and again after every edit; until
  then `load` errors ("needs acceptance"), it does not fall back to the built-in.
- An override must be a nonempty UTF-8 file. A local override applies to every checkout sharing
  the git common directory.
- The kernel takes `repo` only when it is in the session's scope.
- Brainstorm and plan-review describe how the conductor calls Council; Council's own prompts live
  under `crates/core/src/council/builtin/`.
- The cookbook's `json` and `graphql` blocks are checked against `Act` and the SDL by tests: change
  them together.

## Tests
- `crates/core/src/playbooks.rs`: `the_playbooks_describe_the_work_and_estimate_scope`,
  `repo_playbooks_use_accepted_contents_and_local_precedence`.
- Cookbook: `the_cookbook_s_actions_exist_with_their_required_args` (`crates/core/src/host.rs`),
  `the_cookbook_s_queries_pass_the_schema` (`crates/kernel/src/host/exec.rs`).
- Kernel: `playbooks_use_the_requested_repo_only_when_it_is_in_scope` (`crates/kernel/src/host/tests.rs`);
  UI: `a_session_chat_reads_its_checkout_s_playbook` (`crates/app/tests/chat.rs`).
- Run: `cargo test -p detached-core playbooks`.
