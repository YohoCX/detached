---
checked: 2026-12-15
covers:
  - crates/app/src/files
---
# crates/app/src/files

## Purpose

Opens, shows and edits files in local and host workspaces: the file tree, Changes, diffs, file
and loose tabs and Markdown preview, all read in the workspace scope the tab captured.

## Public API

- `files::open_paths(cx, paths)` opens paths from the OS or the command line (`cli_paths`, `url_paths`, `listen`).
- `files::open(cx, loc)` opens a repository file and records it in navigation.
- `files::show_diff(cx, doc, focus)` shows a diff in the selected workspace.
- `content::tab` is the scoped resource that loads a tab's text or image bytes and its draft.

## Flow

1. `open.rs` waits for the workspace listing before an OS or CLI open. The serving kernel
   canonicalizes the path and picks the deepest checkout, else a loose tab. A Markdown link keeps
   its source workspace and session.
2. `tree.rs` loads the root, and ignored folders lazily, from the scoped kernel; Changes compares
   against the merge base there, and Quick Look reads file and diff data there too.
   **Copy full path** uses the row under the pointer, even if a file in another checkout is
   selected. It works for files, folders and checkout roots. The client writes the full path
   to its clipboard using the host's path separators (`crates/app/src/files/tree.rs`).
3. Tabs capture their scope when created. Working-tree files reload on head and file watches,
   diffs on head, refs (for revision sides), status changes (for index sides) and file watches
   (for worktree sides), loose tabs on file watches and window activation, revisions on refs and
   head. Held views reload after reconnect.
4. Images decode on the client. Markdown renders through `kit::markdown` with app-specific
   link and inline-image callbacks (`crates/app/src/files/markdown.rs`) and follows the
   `viewer.mdPreview` preference; the preview reads the editor buffer, watches relative images in
   the captured scope and opens web links locally.
5. Save sends the buffer through the tab's scoped write. The host checks the base version and
   keeps line endings; on a mismatch Reload takes the host text and Keep mine adopts the new base
   for the next Save. A read started before the save is followed by a fresh one.
6. A disconnected tab keeps its buffer; after a lost acknowledgment a fresh read can confirm the
   save. A dirty buffer goes to the client's draft store a second after the last change, every
   eight seconds while one types without a rest, at quit and when a window closes; opening the tab
   recovers the draft even with the host offline.
7. The Files settings page and the tree's Hide edit the selected machine's hidden
   names; the tree reads them from that machine's settings snapshot.
8. The session room's base-to-worktree diff and Preview lens read in the captured scope; Preview
   loads indexed document paths and README availability through a named resource.

## Gotchas

- Checkout names, relative paths and revisions resolve on the serving machine. Historical and
  archived tabs are read-only.
- Drafts are keyed by machine, workspace and path; old local drafts move into the opening
  workspace on first load.
- Text reads of a symlink show its target name; image reads may follow a symlink inside the checkout.
  Loose Markdown embeds resolve from the document's directory.
- Files over 5 MiB are not loaded (`MAX_SIZE` in `core::git::diff`); a corrupt image shows a decode error.
- Host paths skip OS reveal and file drag. A load leaves focus with an open overlay such as Quick Look.

## Tests

- `crates/app/tests/person/files.rs`: the tree, revisions, pictures, Markdown, going back.
- `crates/app/tests/person/edits.rs`: saving, conflicts with the disk, drafts, files from outside.
- `crates/app/tests/person/diffs.rs`, `forms.rs`: changes and diffs, files that a plugin reads.
- `crates/app/tests/markdown.rs`: what links and images of others may reach.
- `crates/app/tests/person/settings.rs` (a page follows the other machine), `crates/app/tests/person/machines.rs`
  (files of another machine).
- Unit tests in `crates/kernel/src/calls/files.rs` (lost save ack over loopback),
  `crates/core/src/git/diff.rs`, `crates/core/src/drafts.rs`, and `files/tree.rs`.
- Run: `make ui-test t=files`.
