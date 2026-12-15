---
checked: 2026-12-15
covers:
  - crates/render/src
---
# crates/render

## Purpose

Markdown rendering on `gpui-kit`'s `TextView`, Mermaid diagram rendering to SVG and syntax
highlighting (tree-sitter grammars and read-only `CodeView`) styled with `ui::theme`. Keeps
file-viewer, workspace and dock link/image policies out of the renderer through callbacks.

## Public API

- `render::Markdown` (`new`, `set_text`, `focus`, `set_image`) with `MarkdownOptions` (`mode`,
  `breaks`, `escape_html`, `resolve_url`, `allow_image`, `load_image`, `on_link`) and
  `MarkdownMode` (`Inline`, `File`, `Chat`).
- `render::ImageFetch` global override for web image fetches in tests; `render::data_image`,
  `render::is_markdown`, `render::is_secure_image`, `render::is_web`, `render::has_scheme`.
- `render::mermaid::render(source, dark)` renders a Mermaid diagram to an SVG `Image`.
- `render::CodeView`, `render::language_for(path)` and `render::fence_language(tag)` map file
  names, extensions and fence aliases to `gpui-kit` tree-sitter grammars (registering Dockerfile
  via `tree-sitter-containerfile`).

## Flow

1. `Markdown::set_text` runs `prepare` (inline for short text, on `kernel::blocking::run` when
   `>= 4 KiB`), dropping hidden HTML elements, rewriting fence aliases, turning disallowed images
   into links, optionally escaping raw HTML and adding hard line breaks, then feeds large documents
   in top-level block chunks so initial layout stays bounded.
2. `https:` images fetch on a dedicated 4-thread pool (`ureq`, or `ImageFetch` in tests), `data:`
   URLs decode off the UI thread, and other approved keys invoke `load_image` (returning a guard
   held until drop so callers can watch and push updates with `set_image`).
3. Mermaid fences render off the UI thread via `mermaid-rs-renderer` per light/dark appearance,
   showing source while drawing and error text on syntax failure.
4. Web links open with `cx.open_url`, `#anchor` links scroll to the matching heading slug, and
   other links invoke `on_link`.

## Gotchas

- `pieces` keeps texts with reference or footnote definitions in one chunk because `gpui-kit`
  resolves definitions only within a chunk; chat streaming forces a reparse when `]:` arrives.
- All `gpui-kit` `tree-sitter-*` grammar features live in `crates/render/Cargo.toml` and unify
  into `gpui-kit`'s global `LanguageRegistry`.

## Tests

- Unit tests in `crates/render/src/code.rs`, `mermaid.rs` and `markdown.rs`.
- App integration tests in `crates/app/tests/files.rs`, `chat.rs` and `council.rs`.
- Run: `cargo test -p detached-render`.
