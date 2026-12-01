---
covers:
  - crates/core/src/playbooks.rs
  - crates/core/src/playbooks
---
# core::playbooks

## Purpose
Provide Markdown instructions for the session chat conducting work, brainstorm, plan review
and the plan loop. The host's `detached_read` query executor loads them
(`crates/kernel/src/host/exec.rs:186`).

## Public API
- `load(name, repo) -> Result<String>` returns the instructions and scope-estimate guidance.
  Names are `work`, `brainstorm`, `plan-review` and `loop`, and `cookbook`: recipes for every
  agent's host tools, served without the scope guidance.

## Flow
1. Without a checkout path, return the Markdown embedded in the binary. A session can read it
   before it has any repositories.
2. For a checkout, look for `<name>.md` in `<git common dir>/detached/local/playbooks/`, then
   in `<checkout>/.detached/playbooks/`. If neither exists, use the built-in file.
3. Append instructions to estimate work items, files, repos, decisions and context fit and to
   apply the owner's corrections. The work playbook sends the agreed scope with the brief.

## Gotchas
- Accept an override's contents in Settings › Sharing. An edited file needs acceptance again,
  and a pending override returns a field error. Omit the checkout to request the built-in.
- Each override is a nonempty UTF-8 file. Shared overrides come from the selected checkout.
  Local overrides apply to all checkouts sharing the git common directory.
- The brainstorm and plan-review playbooks describe how the conductor calls Council. Council's
  participant prompts and stage graphs live under `crates/core/src/council/builtin/`.
- The work playbook points the conductor to `gate` for a trusted checkout's configured check.
- The loop playbook limits commits to the stage branch and directs the conductor to seek
  confirmation at trust checkpoints.

## Tests
- `the_cookbook_s_actions_exist_with_their_required_args` (`crates/core/src/host.rs`) and
  `the_cookbook_s_queries_pass_the_schema` (`crates/kernel/src/host/exec.rs`) keep the cookbook's
  `json` and `graphql` blocks valid.
- Core tests in `crates/core/src/playbooks.rs` cover the built-ins, local precedence and
  acceptance after edits. Run with `cargo test -p detached-core playbooks`.
- Host and session tests cover the scoped query and a chat with an empty repository list.
  The headless chat test in `crates/app/tests/chat.rs` reads a named session's checkout override.
