//! Text by its role. One line cuts off with dots and gives way to its neighbors.

use gpui_kit::base::TestTextExt;
use gpui_kit::{
    App, FontWeight, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window,
    div, prelude::FluentBuilder, relative,
};

use crate::theme::{Tone, theme};
use crate::tokens;

#[derive(IntoElement)]
pub struct Text {
    text: SharedString,
    size: Pixels,
    weight: FontWeight,
    leading: f32,
    tone: Option<Tone>,
    mono: bool,
    wraps: bool,
}

fn text(text: impl Into<SharedString>, size: Pixels, weight: FontWeight, leading: f32) -> Text {
    Text {
        text: text.into(),
        size,
        weight,
        leading,
        tone: None,
        mono: false,
        wraps: false,
    }
}

pub fn title(s: impl Into<SharedString>) -> Text {
    text(s, tokens::text::title(), FontWeight::MEDIUM, 1.2)
}

pub fn heading(s: impl Into<SharedString>) -> Text {
    text(s, tokens::text::heading(), FontWeight::MEDIUM, 1.4)
}

pub fn body(s: impl Into<SharedString>) -> Text {
    text(s, tokens::text::body(), FontWeight::NORMAL, 1.45)
}

pub fn small(s: impl Into<SharedString>) -> Text {
    text(s, tokens::text::small(), FontWeight::NORMAL, 1.45)
}

pub fn tiny(s: impl Into<SharedString>) -> Text {
    text(s, tokens::text::tiny(), FontWeight::NORMAL, 1.45)
}

/// A path, a command, a branch: read letter by letter.
pub fn code(s: impl Into<SharedString>) -> Text {
    Text {
        mono: true,
        ..small(s)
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
}

impl RenderOnce for Text {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .min_w_0()
            .text_size(self.size)
            .line_height(relative(self.leading))
            .font_weight(self.weight)
            .when_some(self.tone, |d, t| d.text_color(t.color(cx)))
            .when(self.mono, |d| d.font_family(theme(cx).mono.clone()))
            .when(!self.wraps, |d| d.truncate())
            .child(self.text.clone().test_text(self.text))
    }
}
