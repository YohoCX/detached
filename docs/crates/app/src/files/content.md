# crates/app/src/files/content.rs

## Purpose

Provide shared image loading and rendering for repository and loose-file tabs in `files::file` and `files::loose`.

## Public API

- `Loaded::read(path, renderer, image, file)` returns decoded image data or core file content. Read and decode errors become display text.
- `image(data, label, cx)` draws a centered image, scaling it down to fit the tab as needed.

## Flow

1. `files::open_paths` opens paths held by the workspace's repos in their session. Other paths open as loose tabs.
2. Both tab types load on the kernel's blocking pool. Recognized image extensions use core's size-limited image readers and GPUI decoding. Repo images can come from the selected checkout or revision.
3. A loose Markdown file uses the same Source/Preview preference as repo Markdown. The preview uses the editor buffer, including unsaved changes.
4. Loose previews resolve relative file links from the source file's location and open them through `open_paths`. Relative inline images load from the Markdown file's directory or its subdirectories.
5. Window activation reloads loose files and updates an open Markdown preview when the editor buffer changes. Repository tabs reload on status updates for their repo.

## Gotchas

- A file with a saved editor draft loads source so the draft can be recovered.
- File loads leave keyboard focus with an open shell overlay, including Quick Look.
- The image reader applies the five MiB file viewer limit. Corrupt images show a decode error in the tab.
- Repository image reads in the working tree stay inside the selected checkout. Loose Markdown embeds use the same boundary check with the document's directory as the root.

## Tests

- `crates/app/tests/open_files.rs` covers loose Markdown editing, saving and reload, plus loose, working-tree and historical image tabs. Run with `cargo test -p detached-app --test open_files`.
- Unit tests in `crates/app/src/files/markdown.rs` cover loose link resolution and inline image boundaries. Core tests in `crates/core/src/git/diff.rs` cover image reads, size limits and checkout boundaries.
