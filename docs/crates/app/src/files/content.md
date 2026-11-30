# crates/app/src/files

## Purpose

Open and display loose files, repository trees, file contents, diffs and Markdown in the local or
host workspace.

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
3. File and diff tabs capture the scope when created. Working-tree files follow status and exact
   file watches, diffs follow status and refs, loose tabs follow file watches and window activation,
   and revision views follow refs. Held views reload after reconnect.
4. Both file tab types decode images on the client and use the Source/Preview preference for
   Markdown. The preview reads the editor buffer. Relative inline images are watched and read in the
   captured scope. Web links open in the client's browser.

## Gotchas

- Main and linked checkout names, relative paths and revisions resolve on the serving machine.
  Host tabs use read-only editors. Local working-tree files recover local drafts.
- Repository text reads show a symlink's target name. Image reads can follow a symlink within the
  selected checkout. Loose Markdown embeds use the document's directory as their root.
- The image reader applies the five MiB file viewer limit. Corrupt images show a decode error.
- Tree expansion and Changes selection use workspace scope. Host paths skip OS-local reveal and
  file drag actions.

## Tests

- `crates/app/tests/files.rs` covers host tree and image tabs, watched loose and repo reloads,
  Markdown navigation, diffs and OS-local open from a host workspace.
- `crates/app/tests/open_files.rs` covers local loose Markdown editing, saving and reload, plus
  loose, working-tree and historical image tabs.
- `crates/kernel/src/calls/files.rs` exercises the file calls over loopback. Core tests in
  `crates/core/src/git/diff.rs` cover file types, image limits, symlinks and checkout boundaries.
