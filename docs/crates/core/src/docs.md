---
checked: 2026-12-07
covers:
  - crates/core/src/docs.rs
  - crates/kernel/src/docs.rs
---
# core::docs

## Purpose
Reads a repo's docs in the layout of docs/decisions/2026-11-12-docs-mechanism.md for the read
tool's `docs`, the Docs app and a turn's "docs may need" item. It only reads: agents write docs.

## Public API
- `Docs::read(repo)`: `index` (whether `docs/INDEX.md` exists), `unread_index_lines` (index lines
  in another form) and `all`: index docs in order (`Kind::Module`), `docs/plans/*.md`
  (`Kind::Plan`), `docs/decisions/` newest first, the three contracts, and other `.md` files under
  `docs/` (`Kind::Unindexed`).
- `Docs::load(env, repo)`: `read`, plus `newer` (covered commits after the doc's own) per doc.
- `Docs::find(query)`: up to two hits, each with its best section or the whole doc.
- `Docs::may_need(changed)`: a `Need` per module doc covering a changed file, with the section to
  check: `Tests` when only test files changed, else `Flow`.
- `kernel::docs::get(cx, repo)`: the `Resource<Docs>`, reloaded on status and window activation;
  `prompt(repo, needs)` and `WRITE_INDEX` are the texts the chat's buttons send.

## Flow
1. An index line is `- <doc> — <covers> — read when <trigger>.`; unparsed index lines are counted
   in `unread_index_lines`, and remaining `docs/**/*.md` files are listed as `Kind::Unindexed`.
2. Front matter sits between two `---` lines; `covers:` is a `- path` list or inline `a, b`, else
   the index line's covers apply. Sections are `## ` headings outside code fences.
3. `find` cuts the query to words (three letters or more, first five letters, no stop words). A
   module doc scores twice its "read when" matches plus path and covers matches; a plan or
   decision, its distinct matching words. Contracts never match.
4. A doc of 100 lines or more answers its best section (twice heading plus text matches; a plan's
   opening passage competes); a shorter one answers whole.
5. `newer` is `git log <doc's last commit>..HEAD -- <covers>`.
6. `Repo.docs(query)` needs an index or a readable plan or decision.
7. After a turn, changed files (both names of a rename) go through `may_need`; the needs become an
   `Item::Docs` after that repo's `Changes`.
8. The Docs page marks a doc with newer commits possibly stale; Needs you does not
   (docs/decisions/2026-12-03-stale-docs-off-needs-you.md).

## Gotchas
- Every index and `covers:` path goes through `inside`: relative, no `..`, no symlink along it, no
  `.env*` part in any case; it reaches git as a `:(literal)` pathspec. A failing doc keeps only
  its error and is never routed or flagged.
- A doc never committed, or a git error, is not stale; uncommitted edits never make one stale.
- `may_need` skips a doc the turn changed itself, and plans and decisions.
- `load` runs two git commands per doc with covers; only the Docs page and the read tool hold it.
- `this_repo_s_docs_keep_the_layout_and_route_the_watcher` fails on this repo's own docs when one
  lacks the five sections, exceeds 150 lines or covers a missing path.

## Tests
- `crates/core/src/docs/tests.rs`: reading, routing, text search, staleness, denied paths, literal
  pathspecs, `may_need`, unindexed docs and unread index lines, and this repo's layout.
- `crates/kernel/src/host/tests.rs`: `docs_route_by_read_when_to_one_section_flag_a_stale_doc_and_write_nothing`,
  `docs_search_plans_and_decisions_in_a_repo_without_an_index`.
- `a_turn_that_changed_a_covered_file_says_which_doc_may_need_an_update` (kernel session tests),
  `crates/app/tests/person/knowledge.rs`.
- `cargo test -p detached-core docs::`; `make agent-test` runs `a_real_claude_reads_the_watcher_s_doc_through_docs`.
