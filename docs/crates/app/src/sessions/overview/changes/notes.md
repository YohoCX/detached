---
checked: 2026-12-02
---
# crates/app/src/sessions/overview/changes/notes.rs

## Purpose

The session room's Changes lens collects feedback on committed and working changes across
checkouts. It sends the open notes to an agent in a single prompt.

## Public API

- `sessions::open_review(session, window, cx)` opens the Changes lens in the selected session
  with the inline diff visible.
- `Review::new(workspace, session)` identifies the persisted batch. `notes(cx)` lists its
  unresolved `Note`s, and `prompt(cx)` composes them without changing the batch.
- `Review::save(anchor, body, cx)` saves or edits a note. `resolve(anchor, cx)` removes one note
  from subsequent sends and `clear(cx)` removes the batch.
- `FilePatch::line(side, number)` reads the source text at a one-based line on either side of
  the whole-file patch.

## Flow

1. Changes compares each checkout's pinned base with its working tree and includes untracked files.
   Open the lens or use Rework in the mission peek. Click a gutter plus or line number in unified
   or split view. The editor in the footer shows the selected anchor.
2. Save the note to show it inline. The footer's count opens a list across all files and
   checkouts in the review, where each note can be edited or resolved.
3. Send to session chat targets the room's primary chat. Choose chat offers the session's open
   chats and New chat. The selected chat receives one prompt with each checkout, file,
   original line number, revision or working tree, reviewed source text and note body.
4. Resolve notes as they are addressed. Each send includes the unresolved notes, including
   those sent previously.

## Gotchas

- Saved notes live in `ui.json`, keyed by workspace and session.
- The diff shows a note inline while its anchored line still matches the reviewed text. If the
  file or line changes, the note remains available in the footer with its original anchor.
  A saved HEAD-to-worktree anchor can still show in the base comparison when its line matches.

## Tests

`crates/core/src/git/patch.rs` covers source line lookup on both sides. `crates/kernel/src/diff_notes.rs`
covers persistence, scoping, prompt text and resolution. `crates/app/tests/session_room.rs` covers
Rework opening Changes, committed files with a saved inline note, adding notes in split and unified
views, keeping an anchor after a line changes, sending a batch from two checkouts, and resending
the unresolved note to a chosen chat.
