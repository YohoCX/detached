---
checked: 2026-12-22
covers:
  - crates/kit/src/markdown.rs
  - crates/kit/src/markdown
  - crates/app/src/files/markdown
---
# Markdown

## Purpose

The one view of Markdown, on `gpui-base`'s `TextView`: answers in a chat and whole files, with
highlighted code, Mermaid diagrams and images. It touches no network and knows no repo: what a link
or an image means comes from the app.

## Public API

- `kit::markdown::Markdown` (`new`, `set_text`, `links`, `focus_handle`, `set_image`) with `Options`:
  `page` (a whole file that scrolls in its own column), `breaks`, `escape_html`, `resolve_url`,
  `allow_image`, `load_image`, `on_link`, `on_link_menu`. `Options::prepare` is the text as shown.
- `kit::markdown::Web`, a global the app sets once: `open` for a link nobody else took, `image` for
  one at `https:`. Without it both do nothing.
- `is_markdown`, `is_web`, `has_scheme`, `is_safe_image`, `data_image`, `percent_decode`.
- `files::markdown_options(links, cx)` and `markdown_options_in(scope, links, chat)` build the options
  for a repo, a loose file, an agent or a forge. `files::ImageFetch` stands for the network in tests.

## Flow

1. `set_text` runs `prepare` (at once for short text, else in the background): hidden HTML goes,
   images the policy refuses become links, raw HTML is escaped and lines broken where asked. A long
   text is then fed in pieces of whole blocks, so the first frame stays short.
2. Code that parses within 2 ms has its colors in the first frame, longer code gets them from the
   background. A diagram is drawn there too, in the theme's colors, and again when they change.
3. `data:` images decode in the background, `https:` ones go to `Web::image` (four threads, 5 MB and
   10 s each), any other to `load_image`, whose handle is dropped when the image leaves the text;
   failed web loads clear on the next `set_text` so they retry.
4. `#heading` scrolls, web links go to `Web::open`, the rest to `on_link`.

## Gotchas

- A text with reference or footnote definitions stays in one piece: they resolve only within one.
- The kit's theme is a global that `appearance::init` sets with the window; a unit test that draws
  Markdown without a window of the app calls `kit::init` itself.
- Action names are global to the app: the kit's namespaces start with `kit_`, as the old kit has the
  plain ones.

## Tests

- `crates/kit/src/markdown/tests.rs`; what the app adds, in `crates/app/src/files/markdown.rs` and
  `crates/app/tests/markdown.rs`, `chat/transcript.rs` and `council/live.rs`.
- Run: `cargo test -p detached-kit markdown`; `make kit` shows it.
