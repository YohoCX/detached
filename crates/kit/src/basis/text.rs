//! Text by its role. One line cuts off with dots and gives way to its neighbors.

use gpui_kit::base::TestTextExt;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window,
    div, prelude::FluentBuilder,
};

use crate::theme::{Tone, theme};
use crate::tokens::{height, text as size};

#[derive(IntoElement)]
pub struct Text {
    text: SharedString,
    size: Pixels,
    weight: FontWeight,
    leading: Pixels,
    tone: Option<Tone>,
    mono: bool,
    wraps: bool,
    keeps_end: bool,
}

fn text(text: impl Into<SharedString>, size: Pixels, leading: Pixels) -> Text {
    Text {
        text: text.into(),
        size,
        weight: FontWeight::NORMAL,
        leading,
        tone: None,
        mono: false,
        wraps: false,
        keeps_end: false,
    }
}

/// The name of a page.
pub fn title(s: impl Into<SharedString>) -> Text {
    text(s, size::title(), size::title() * 1.3).strong()
}

/// A name over a page's part, a question, a chat.
pub fn heading(s: impl Into<SharedString>) -> Text {
    body(s).strong()
}

/// What is said in a chat.
pub fn body(s: impl Into<SharedString>) -> Text {
    text(s, size::body(), height::prose())
}

/// Ordinary words: rows, buttons, notes.
pub fn small(s: impl Into<SharedString>) -> Text {
    text(s, size::small(), height::words())
}

/// Small words: times, counts, names of groups.
pub fn tiny(s: impl Into<SharedString>) -> Text {
    text(s, size::tiny(), height::words())
}

/// A path, a command, a branch: read letter by letter.
pub fn code(s: impl Into<SharedString>) -> Text {
    Text {
        mono: true,
        ..text(s, size::code(), height::words())
    }
}

/// Lines added or removed.
pub(crate) fn count(s: impl Into<SharedString>) -> Text {
    Text {
        mono: true,
        ..text(s, size::count(), height::words())
    }
}

impl Text {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = Some(tone);
        self
    }

    pub fn dim(self) -> Self {
        self.tone(Tone::Dim)
    }

    pub fn faint(self) -> Self {
        self.tone(Tone::Faint)
    }

    pub fn strong(mut self) -> Self {
        self.weight = FontWeight::MEDIUM;
        self
    }

    pub fn wraps(mut self) -> Self {
        self.wraps = true;
        self
    }

    /// Loses its beginning, not its end, where it has no room.
    pub(crate) fn keeps_end(mut self) -> Self {
        self.keeps_end = true;
        self
    }
}

impl RenderOnce for Text {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .min_w_0()
            .text_size(self.size)
            .line_height(self.leading)
            .font_weight(self.weight)
            .when_some(self.tone, |d, t| d.text_color(t.word(cx)))
            .when(self.mono, |d| d.font_family(theme(cx).mono.clone()))
            .when(!self.wraps, |d| d.truncate())
            .when(self.keeps_end, |d| d.text_ellipsis_start().text_right())
            .child(self.text.clone().test_text(self.text))
    }
}
