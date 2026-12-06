---
checked: 2026-12-07
---
# crates/app/src/sessions/overview/changes/notes.rs

## Purpose

Diff Notes in the session room's Changes lens: line feedback on committed and working changes
across the session's checkouts, sent to a chat as one prompt.

## Public API

- `sessions::open_review(session, window, cx)` selects the session and opens its room on Changes.
- `kernel::diff_notes::Review::new(workspace, session)` names the batch; `save`, `resolve`, `clear`
  edit it and `prompt(cx)` composes it without changing it.
- `FilePatch::line(side, number)` reads the source text at a one-based line on either side.

## Flow

1. Changes compares each checkout's selected base (its merge base) with the working tree,
   untracked files included. Rework in the mission peek and `review.rework` open it.
2. A gutter plus or line number, unified or split, opens the footer editor on that `Anchor`
   (doc, side, line, reviewed source text). Saving shows the note inline.
3. The footer's count lists every note across files and checkouts, to edit or resolve.
4. Send to session chat targets the room's primary chat; Choose chat offers the session's open
   chats and New chat. The prompt gives each checkout, location, revision, reviewed line and body.
5. Sending keeps the batch: each send carries every unresolved note.

## Gotchas

- Notes persist in `ui.json` under `review.notes.<workspace>.<session>`.
- A note shows inline only while its line still reads as the saved source; otherwise only the
  footer lists it. A HEAD-to-worktree note also shows in the base comparison when its line matches.
- No send while a draft is open or after the workspace or session switched.

## Tests

`reads_each_side_of_a_patch_by_source_line_number` (`crates/core/src/git/patch.rs`),
`batches_notes_by_session_and_keeps_them_until_resolved` (`crates/kernel/src/diff_notes.rs`),
`diff_notes_batch_across_checkouts_and_resend_only_unresolved_notes` and
`changes_lens_lists_committed_files_and_keeps_a_diff_note_inline` (`crates/app/tests/session_room.rs`).
Run `make ui-test t=session_room`.
