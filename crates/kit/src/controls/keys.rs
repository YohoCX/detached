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
    let Ok(stroke) = Keystroke::parse_with_os(chord, cx.platform_info().os) else {
        return vec![chord.into()];
    };
    let m = stroke.modifiers;
    let held = [
        (m.control, "⌃", "Ctrl"),
        (m.alt, "⌥", "Alt"),
        (m.shift, "⇧", "Shift"),
        (m.platform, "⌘", "Super"),
    ];
    let held = held.into_iter().filter(|(on, ..)| *on);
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
        |(_, sign, word)| pick(mac, sign, word),
    );
    held.map(|(_, sign, word)| pick(mac, sign, word))
        .chain([key])
        .collect()
}

fn pick(mac: bool, sign: &str, word: &str) -> String {
    if mac { sign } else { word }.into()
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
        let words = strokes.clone().flat_map(|s| names(s, false, cx));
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

    use super::{chord, names};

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
}
