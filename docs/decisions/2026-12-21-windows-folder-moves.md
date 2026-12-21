# Folder moves on Windows keep copy-and-say when an external handle is open

2026-12-21, after auditing Detached's own file handles and watcher subscriptions.

- **Detached's own handles:** file tabs (`files/content.rs`, `kernel::calls::files`,
  `core::git::diff`) and store readers (`core::store`, `core::skills`) read into memory and close
  their `File` handles immediately. The file watcher (`core::watch::subscribe`) no longer adds a
  non-recursive watch on a watched file's parent directory when an ancestor is already watched
  recursively on Windows, so having a skill's `SKILL.md` open in a tab no longer holds a directory
  handle on the skill folder.
- **External handles:** when another process (an editor, a shell whose working directory is inside
  the folder, or an antivirus scanner) holds an open handle inside a folder item, Windows refuses
  `fs::rename` of that folder. `core::store::copy_move` keeps its existing behavior: publish the
  copy at the destination, leave the original in place, and return an error naming both paths so
  the owner can remove one once the handle closes.

Why: Windows does not allow renaming a directory that contains an open file or directory handle,
and Detached cannot release handles owned by another process.

Rejected: deleting the source tree after copying when rename fails, which would silently lose
writes made through an open handle after the snapshot was read; or polling and retrying the rename
indefinitely, which can stall until the user closes an external program.
