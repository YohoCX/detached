---
checked: 2026-12-02
---
# crates/app/src/ui/appearance.rs

## Purpose

Settings › Appearance controls the theme, mode and text size for the desktop. Text size defaults
to 100% and moves in steps of 10 percentage points from 80% to 200%.

## Public API

- `Settings::text_size()` reads the saved percentage from the local settings snapshot.
- `AppState::change_text_size(change)` applies a change to the saved percentage and persists it
  through `AppState::update`.
- `text` and `doc` expose scaled typography in `crates/app/src/ui/theme.rs`.

## Flow

The settings loaded at startup supply the first frame's scale. The Appearance controls, View menu
and keyboard shortcuts share the text-size actions. The actions queue writes to
`appearance.textSize` in `settings.json`. When the kernel refreshes its local snapshot, the UI
updates its scale and the kit's font sizes and redraws every window.

## Gotchas

- The setting belongs to the desktop, so switching to a host workspace keeps that desktop's size.
- The kit's diff renderer also uses the window rem size to calculate its font size. The app passes
  the baseline rem size to that calculation so the diff scales once.

## Tests

- `crates/core/src/settings.rs` covers the default, clamping and preservation of appearance keys.
- `crates/app/tests/theme.rs` covers the saved size at startup, the Appearance control, font
  tokens and shortcuts while a text input has focus.
