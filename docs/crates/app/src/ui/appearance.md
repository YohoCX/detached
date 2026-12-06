---
checked: 2026-12-07
---
# crates/app/src/ui/appearance.rs

## Purpose

Settings › Appearance: theme, mode, themes folder and the desktop's text size (default 100%,
80–200% in steps of 10).

## Public API

- `appearance::register(cx)` adds `text.increase`, `text.decrease`, `text.reset` (View menu, keys).
- `core::settings::Settings::text_size()` reads `appearance.textSize`, clamped to a step;
  `AppState::change_text_size(change)` writes it through `AppState::update`.
- `theme::text` and `theme::doc` give typography scaled by it.

## Flow

`main` seeds the saved size so the first frame uses it. The page and the actions call
`theme::change_text_size`, which queues each write after the last. When the `Settings` snapshot
reloads with a new size, the kit's font sizes follow and every window redraws.

## Gotchas

- The size is the desktop's: a host workspace keeps it. Theme and mode live in `ui.json`.
- The kit's diff renderer also scales by the rem size, so the diff is drawn at `BASE_FONT_SIZE`
  rem to scale once.

## Tests

`text_size_defaults_and_clamps` (`crates/core/src/settings.rs`); `crates/app/tests/theme.rs`,
including `text_size_persists_and_shortcuts_work_in_an_input`. Run `make ui-test t=theme`.
