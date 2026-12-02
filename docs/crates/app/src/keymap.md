---
checked: 2026-12-02
---
# crates/app/src/keymap.rs

## Purpose

Loads Detached's default chords and per-action overrides. The shell uses GPUI's pending input
to show which-key and the app's click handlers to activate two-letter navigation labels.

## Public API

- `defaults(mac)` lists the platform's direct defaults. `bindings(overrides, mac)` adds the
  default leader sequences and applies per-action overrides.
- `parse(s, mac)` and `format(chord, mac)` translate between configuration chords and display text.
- `load(core, cx)` reads `keymap.json` on the pool and calls `bind(overrides, cx)` once at startup.
- `chord_for(id, cx)` and `tip(title, id, cx)` display an action's primary chord.
- `action_of(keystroke, cx)` looks up a single bound keystroke for terminal routing.
- `page(window, cx)` builds the Settings Keymap page.
- `DoubleShift` tracks lone Shift taps. `CONTEXT`, `REVIEW`, `VIEWER`, and `SWITCHER` define scopes.

## Flow

1. GPUI matches the effective bindings in the current focus context. Detached's default leader
   is Cmd+Shift+Space. An override supplies one chord or a space-separated sequence for that action.
2. The shell observes GPUI's pending input. Which-key displays the remaining strokes and registered
   action names returned for the current prefix. The hint preserves the current focus.
3. `hints.open` snapshots the visible, enabled controls in the shell window. The label widget uses
   hitboxes from the last painted frame to account for scrolling and occlusion.
4. Typing the first letter filters the badges. The second clears them and invokes the current
   control's handler after checking its element path, bounds and available name.
5. `HintClick::on_hint_click` shares a control's primary click handler with the labels. Kit
   buttons, checkboxes, and select triggers use their keyboard activation paths.

## Gotchas

- An action override replaces all its default chords and its leader sequence. An empty override
  unbinds it. Increase Text Size accepts Cmd+=, Cmd+Shift+= and Cmd++ by default.
- Sequences and labels require navigation focus. Input and Terminal contexts keep their keystrokes.
- Text-size shortcuts reach the app from focused inputs, editors and terminals.
- The label snapshot lasts until selection, cancellation, a mouse press, scrolling, or loss of focus.
- Two lowercase letters provide 676 labels in a window.

## Tests

- `crates/app/src/keymap.rs` covers sequence parsing, override precedence, label uniqueness, and
  the keymap contract in `docs/KEYMAP.md`.
- `crates/app/tests/keymap.rs` covers remapped sequences, label activation, sheet occlusion,
  cancellation, and typing in the palette. Run with `cargo test -p detached-app --test keymap`.
