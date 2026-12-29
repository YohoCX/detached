---
checked: 2026-12-23
---
# crates/app/src/sessions/changes/notes.rs

## Purpose

Notes on the lines of the Changes tool: feedback on committed and working changes across the
mission's repositories, sent to its agent as one prompt.

## Public API

- `kernel::diff_notes::Review::new(workspace, session)` names the batch; `save`, `resolve`, `clear`
  edit it and `prompt(cx)` composes it without changing it.
- `FilePatch::line(side, number)` reads the source text at a one-based line on either side.

## Flow

1. Changes lists the files against the target branch or a picked branch or commit, those not committed, or those of the last
   turn; a picked file shows its diff below the list, beside it when the panel is wide.
2. `+` beside a line, unified or split, opens a field under it on that `Anchor` (doc, side, line,
   reviewed source text). A note is saved with each change of
   its field, and Cancel puts back what stood there; it shows under its line, with Edit and Remove.
3. The foot counts the notes across files and repositories; Send gives them to the mission's agent.

## Gotchas

- Notes persist in `ui.json` under `review.notes.<workspace>.<session>`, seen marks under
  `changes.seen` per comparison mode.
- A note shows under its line only while the line still reads as the saved source; otherwise only
  the foot lists it. A HEAD-to-worktree note also shows in the base comparison when its line matches.

## Tests

`reads_each_side_of_a_patch_by_source_line_number` (`crates/core/src/git/patch.rs`),
`batches_notes_by_session_and_keeps_them_until_resolved` (`crates/kernel/src/diff_notes.rs`),
`changes_of_two_repositories_are_read_and_noted` (`crates/app/tests/person/panel.rs`).
Run `cargo test -p detached-app --test person panel::`.
