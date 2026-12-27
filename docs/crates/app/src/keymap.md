---
checked: 2026-12-09
covers:
  - crates/app/src/keymap.rs
  - crates/kit/src/frame/hints.rs
---
# crates/app/src/keymap.rs

## Purpose

Binds the default chords, leader sequences and per-action overrides from `keymap.json`, and
draws which-key and the two-letter navigation labels (`crates/kit/src/frame/hints.rs`).

## Public API

- `defaults(mac)` lists direct defaults with the non-macOS substitutes; `bindings(overrides, mac)`
  adds the leader sequences and applies overrides.
- `parse(s, mac)` and `format(chord, mac)` convert between config text and `Chord`.
- `load(core, cx)` reads `keymap.json` on the pool and calls `bind(overrides, cx)`, once per app.
- `chord_for(id, cx)` and `tip(title, id, cx)` show an action's primary chord, `keys_for(id, cx)` gives it
  to the kit's `keys`, `act_item` is a menu's row of an action with its keys; `action_of` maps a
  single keystroke to its action for terminal routing.
- `page(window, cx)` builds the Settings Keymap page.
- `DoubleShift` detects two lone Shift taps within 300 ms; `CONTEXT`, `REVIEW`, `VIEWER`,
  `SWITCHER` name the key contexts.

## Flow

1. `bind` replaces Detached’s bindings while retaining the kit’s. It registers each chord in
   reverse so GPUI, which tries the latest binding first, picks the
   first one listed. `review.*` ids bind in the Review context, the rest in `Detached` and `Viewer > Input`.
2. The leader is Cmd+Shift+Space followed by O, R, S, T or F (`LEADER_DEFAULTS`).
3. Which-key (`which_key`) reads GPUI's pending input and lists the remaining strokes of
   enabled actions for that prefix, without moving focus.
4. `hints.open` (F) snapshots the visible, enabled controls, using last frame's hitboxes so
   scrolled or covered ones drop out.
5. The first letter filters the badges; the second invokes the control after rechecking its path,
   bounds and name. `HintClick::on_hint_click` shares the control's click handler with its label.
6. In the session switcher, `secondary-1`..`secondary-6` jump to recent sessions.
7. The Keymap recorder checks exact and prefix conflicts against the effective chords. Saving
   atomically replaces the selected entry in `keymap.json` and applies the updated bindings.
   Reload reads changes made to the file outside Settings.

## Gotchas

- An override replaces all of an action's default chords and its leader sequence; an empty one
  unbinds it. Unknown ids are skipped; plugin ids are accepted.
- A `keymap.json` read error is reported as a config problem and the defaults are bound.
- Sequences and `hints.open` bind only under `Detached && !Input && !Terminal`, so text fields
  and terminals keep their keys.
- Increase text size has three defaults (Cmd+=, Cmd+Shift+=, Cmd++)
  ([decision](../../../decisions/2026-12-01-text-size-keys.md)).
- Labels last until a pick, Escape, a mouse press, a scroll or focus loss; there are at most 676.

## Tests

- Unit tests in `crates/app/src/keymap.rs`: parsing, override precedence, labels, and the
  contract against `docs/KEYMAP.md`.
- `crates/app/tests/person/keys.rs`: a changed key, what may follow the first keys, letters that
  press; `lists.rs`: the list of keys.
- Run: `cargo test --workspace --test person -- keys::`.
