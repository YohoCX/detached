---
checked: 2026-12-23
covers:
  - crates/app/src/appearance.rs
  - crates/app/src/appearance/files.rs
  - crates/kit/src/theme/file.rs
  - crates/core/src/settings.rs
---
# crates/app/src/appearance.rs

## Purpose

The theme in use and the text's size: which theme is chosen, its file, light or dark, and how big
ordinary words are (default 100%, 80–200% in steps of 10).

## Public API

- `init(cx)` loads the fonts, shows the chosen theme and follows its file, the plugins, `ui.json`
  and the settings; `ready(cx)` says that the files were read once.
- `names`, `choose`, `mode`, `set_mode`, `is_dark`, `error`, `previews` serve Settings › Appearance;
  `follow(window, cx)` takes the system's appearance from a window.
- `kit::theme::file` parses a theme and holds the bundled ones; `appearance/files.rs` finds the
  chosen one among the kit's, the user's files and the plugins'.
- `register(cx)` adds `text.increase`, `text.decrease`, `text.reset` (View menu, keys).
- `core::settings::Settings::text_size()` reads `appearance.textSize`, clamped to a step;
  `AppState::change_text_size(change)` writes it through `AppState::update`.

## Flow

`main` seeds the saved size so the first frame uses it. `show` builds a `kit::Theme` of the file, the
mode, the ground and the size, and installs it when it differs from the one in use: every window
redraws and `kit::tokens` follow the size. A file that does not parse keeps the last good theme and
says why in a notice.

## Gotchas

- The size is the desktop's: a host workspace keeps it. Theme and mode live in `ui.json`.
- The window's edge on Linux is gpui-component's, which has its own theme: `show` copies ours into it.

## Tests

`text_size_defaults_and_clamps` (`crates/core/src/settings.rs`), the unit tests of
`crates/kit/src/theme/` and `crates/app/src/appearance/files.rs`, and `crates/app/tests/theme.rs`.
Run `make ui-test t=theme`.
