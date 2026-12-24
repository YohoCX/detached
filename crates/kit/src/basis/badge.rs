//! A square of two letters for a workspace, in a stable color from its name.

use gpui_kit::base::TestTextExt;
use gpui_kit::{
    App, FontWeight, Hsla, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window,
    div,
};

use crate::theme::{colors, theme};
use crate::tokens::{ICON, height, radius, text};

#[derive(IntoElement)]
pub struct Badge {
    letters: SharedString,
    hash: u32,
}

/// Two letters of `name` (first of two words, else first two) on a quiet ground.
pub fn badge_of(name: impl AsRef<str>) -> Badge {
    let name = name.as_ref();
    Badge {
        letters: letters(name).into(),
        hash: hash(name),
    }
}

fn letters(name: &str) -> String {
    let mut words = name
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty());
    let (first, second) = match (words.next(), words.next()) {
        (Some(a), Some(b)) => (a.chars().next(), b.chars().next()),
        (Some(a), None) => {
            let mut chars = a.chars();
            (chars.next(), chars.next())
        }
        _ => {
            let mut chars = name.chars().filter(|c| !c.is_whitespace());
            (chars.next(), chars.next())
        }
    };
    let mut out = String::new();
    if let Some(c) = first {
        out.extend(c.to_uppercase().take(1));
    }
    if let Some(c) = second {
        out.extend(c.to_lowercase().take(1));
    }
    out
}

fn hash(name: &str) -> u32 {
    name.bytes().fold(0x811c_9dc5u32, |h, b| {
        (h ^ u32::from(b)).wrapping_mul(0x0100_0193)
    })
}

/// The first letter of `name` in the room of an icon, for what has none of its own.
pub fn initial(name: &str, cx: &App) -> impl IntoElement + use<> {
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    // As large as the square, whatever the size of the text.
    let font = ICON * 0.65;
    div()
        .flex()
        .flex_none()
        .items_center()
        .justify_center()
        .size(ICON)
        .rounded(radius::JOINT)
        .border_1()
        .border_color(colors(cx).t3)
        .text_size(font)
        .line_height(font * 1.2)
        .font_weight(FontWeight::SEMIBOLD)
        .child(letter)
}

impl RenderOnce for Badge {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let dark = colors(cx).dark();
        let lane = theme(cx).lane(self.hash);
        let ground = lane.opacity(if dark { 0.18 } else { 0.14 });
        let ink = Hsla {
            l: if dark {
                lane.l.max(0.68)
            } else {
                lane.l.min(0.38)
            },
            ..lane
        };
        let size = height::badge();
        let font = text::badge();
        div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .size(size)
            .rounded(radius::LETTER)
            .bg(ground)
            .text_color(ink)
            .text_size(font)
            .line_height(font * 1.2)
            .font_weight(FontWeight::SEMIBOLD)
            .child(self.letters.clone().test_text(self.letters))
    }
}

#[cfg(test)]
mod tests {
    use super::{hash, letters};

    #[test]
    fn picks_first_of_two_words_else_first_two_letters() {
        assert_eq!(letters("Personal"), "Pe");
        assert_eq!(letters("Work"), "Wo");
        assert_eq!(letters("Open source"), "Os");
        assert_eq!(letters("Open Source"), "Os");
        assert_eq!(letters("home-lab"), "Hl");
        assert_eq!(letters("a"), "A");
        assert_eq!(letters(""), "");
    }

    #[test]
    fn hash_is_stable() {
        assert_eq!(hash(""), 0x811c_9dc5);
        assert_eq!(hash("a"), 0xe40c_292c);
        assert_eq!(hash("Personal"), hash("Personal"));
        assert_ne!(hash("Personal"), hash("Work"));
    }
}
