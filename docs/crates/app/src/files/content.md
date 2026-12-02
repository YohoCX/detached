---
checked: 2026-12-02
---
# crates/app/src/files

## Purpose

Open, display and edit files in local and host workspaces. The file tree, diffs and Markdown
preview use the same captured workspace as the open tab.

## Public API

- `files::open_paths(cx, paths)` opens files handed over by the client OS or command line.
- `files::open(cx, loc)` opens a repository file and records it in navigation.
- `files::show_diff(cx, doc, focus)` shows a diff for the selected workspace.
- `content::tab` loads text or decodes image bytes for file tabs through a scoped resource.

## Flow

1. `files/open.rs` waits for the local listing for Finder and CLI opens. A Markdown link keeps its
   source workspace and session while the named call resolves the path. The serving kernel
   canonicalizes paths and chooses the deepest checkout or a loose tab.
2. `files/tree.rs` loads the root or lazy ignored-folder children from the scoped kernel. Changes
   compares against the merge base on that kernel. Quick Look reads file and diff data there too.
   Tree names and status letters stay monochrome, with red for conflicts.
3. File and diff tabs capture the scope when created. Working-tree files follow status and exact
   file watches, diffs follow status and refs, loose tabs follow file watches and window activation,
   and revision views follow refs. Held views reload after reconnect.
4. Both file tab types decode images on the client and use the Source/Preview preference for
   Markdown. The preview reads the editor buffer. Relative inline images are watched and read in the
   captured scope. Web links open in the client's browser.
5. Save sends the editor text through the tab's scoped write call. The host verifies the base
   version of a remote edit before writing and preserves line endings. When the file changed,
   Reload takes the host text and Keep mine adopts the newer base for the user's next Save.
   A confirmed result queues a fresh read if an earlier read is still running, so the editor
   keeps the saved version or conflict until the fresh read finishes.
6. A disconnected tab keeps its editor buffer. After a lost acknowledgment, a fresh read can
   confirm the saved text. An unprompted window close or quit keeps dirty buffers in the
   client's draft store. Opening the tab can recover its draft even with the host offline.
7. The Files settings page and the tree's Hide action edit the selected machine's rules. The
   file tree reads hidden and nesting rules from that machine's settings snapshot.
8. The session room uses the captured scope for its base-to-worktree diff and Markdown preview. The
   Preview lens loads indexed document paths and README availability through a named resource.
   It reads the selected Markdown file and resolves its links in the same workspace.

## Gotchas

- Main and linked checkout names, relative paths and revisions resolve on the serving machine.
  Historical and archived tabs are read-only. Drafts are keyed by machine, workspace and file
  path. Existing local drafts move into the opening workspace when first loaded. Opening a
  file with a saved draft loads its source so the draft can be recovered.
- Repository text reads show a symlink's target name. Image reads can follow a symlink within the
  selected checkout. Loose Markdown embeds use the document's directory as their root.
- The image reader applies the five MiB file viewer limit. Corrupt images show a decode error.
- Tree expansion and Changes selection use workspace scope. Host paths skip OS-local reveal and
  file drag actions.
- File loads leave keyboard focus with an open shell overlay, including Quick Look.

## Tests

- `crates/app/tests/files.rs` covers host tree and image tabs, watched loose and repo reloads,
  Markdown navigation, diffs and OS-local open from a host workspace. It also covers save
  conflicts, retry, and reopening a host draft while offline.
- `crates/app/tests/open_files.rs` covers local loose Markdown editing, saving and reload, plus
  loose, working-tree and historical image tabs.
- `crates/app/tests/settings.rs` checks hidden and nesting rules against separate host and
  client settings stores.
- `crates/app/tests/remote.rs` compares the home and remote session-room previews and opens
  Quick Look with a dropping link while the host's path is readable in the test process.
- `crates/kernel/src/calls/files.rs` exercises file calls and a lost save acknowledgment over
  loopback. Core tests in `crates/core/src/git/diff.rs` and `crates/core/src/drafts.rs` cover
  file validation, conditional writes and draft isolation.
