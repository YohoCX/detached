//! A chord drawn as its keys: symbols on macOS, words elsewhere.

use gpui_kit::{
    App, InteractiveElement, IntoElement, Keystroke, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div,
};

use crate::basis::{row, tiny};
use crate::theme::colors;
use crate::tokens::{height, radius, space};

#[derive(IntoElement)]
pub struct Keys(SharedString);

/// `chord` in GPUI's syntax, such as `secondary-shift-k`; a space stands between keys pressed in turn.
pub fn keys(chord: impl Into<SharedString>) -> Keys {
    Keys(chord.into())
}

/// `chord` in one word: `⇧⌘K` or `Ctrl+Shift+K`.
pub(crate) fn chord(chord: &str, cx: &App) -> String {
    let mac = cx.platform_info().is_mac();
    let strokes = chord.split_whitespace();
    let strokes = strokes.map(|s| names(s, mac, cx).join(if mac { "" } else { "+" }));
    strokes.collect::<Vec<_>>().join(" ")
}

/// The keys of one stroke.
fn names(chord: &str, mac: bool, cx: &App) -> Vec<String> {
    parts(chord, mac, false, cx)
}

/// `spoken` are words for a screen reader, where a Mac draws signs.
fn parts(chord: &str, mac: bool, spoken: bool, cx: &App) -> Vec<String> {
    let Ok(stroke) = Keystroke::parse_with_os(chord, cx.platform_info().os) else {
        return vec![chord.into()];
    };
    let m = stroke.modifiers;
    let held = [
        (m.control, "⌃", "Control", "Ctrl"),
        (m.alt, "⌥", "Option", "Alt"),
        (m.shift, "⇧", "Shift", "Shift"),
        (m.platform, "⌘", "Command", "Super"),
    ];
    let held = held
        .into_iter()
        .filter(|(on, ..)| *on)
        .map(|(_, sign, mac_word, word)| {
            String::from(match (mac, spoken) {
                (true, false) => sign,
                (true, true) => mac_word,
                (false, _) => word,
            })
        });
    let named = [
        ("up", "↑", "Up"),
        ("down", "↓", "Down"),
        ("left", "←", "Left"),
        ("right", "→", "Right"),
        ("enter", "⏎", "Enter"),
        ("tab", "⇥", "Tab"),
        ("backspace", "⌫", "Backspace"),
        ("delete", "⌦", "Delete"),
        ("escape", "Esc", "Esc"),
        ("space", "Space", "Space"),
        ("shift", "⇧", "Shift"),
        ("pageup", "PgUp", "PgUp"),
        ("pagedown", "PgDn", "PgDn"),
        ("home", "Home", "Home"),
        ("end", "End", "End"),
    ];
    let key = (named.into_iter().find(|(key, ..)| *key == stroke.key)).map_or_else(
        || stroke.key.to_uppercase(),
        |(_, sign, word)| String::from(if mac && !spoken { sign } else { word }),
    );
    held.chain([key]).collect()
}

impl RenderOnce for Keys {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = colors(cx);
        let mac = cx.platform_info().is_mac();
        let cap = |name: String| {
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(height::letter())
                .min_w(height::letter())
                .px(space::XS)
                .rounded(radius::LETTER)
                .bg(c.at)
                .child(tiny(name).dim())
        };
        let strokes = self.0.split_whitespace();
        let words = strokes.clone().flat_map(|s| parts(s, mac, true, cx));
        row()
            .id(self.0.clone())
            .role(Role::Label)
            .aria_label(words.collect::<Vec<_>>().join(" "))
            .flex_none()
            .gap(space::SM)
            .children(strokes.map(|s| {
                let caps = names(s, mac, cx).into_iter().map(cap);
                row().gap(space::XS).children(caps)
            }))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::TestAppContext;

    use super::{chord, names, parts};

    #[gpui_kit::test]
    fn a_chord_is_symbols_on_a_mac_and_words_elsewhere(cx: &mut TestAppContext) {
        cx.update(|cx| {
            assert_eq!(names("cmd-shift-k", true, cx), ["⇧", "⌘", "K"]);
            assert_eq!(names("ctrl-alt-up", false, cx), ["Ctrl", "Alt", "Up"]);
            assert_eq!(names("escape", true, cx), ["Esc"]);
            assert_eq!(names("cmd--", true, cx), ["⌘", "-"]);
            assert_eq!(names("shift", false, cx), ["Shift"]);
            assert_eq!(chord("no-such-chord x", cx), "no-such-chord X");
            assert_eq!(names("no-such-chord", true, cx), ["no-such-chord"]);
        });
    }

    #[gpui_kit::test]
    fn keys_are_read_aloud_in_words(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let said = |chord, mac| parts(chord, mac, true, cx).join(" ");
            assert_eq!(said("alt-ctrl-shift-up", true), "Control Option Shift Up");
            assert_eq!(said("alt-ctrl-shift-up", false), "Ctrl Alt Shift Up");
        });
    }
}
