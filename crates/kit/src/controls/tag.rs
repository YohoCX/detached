//! A small word on what it stands beside: a branch, a kind, a state.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, RenderOnce, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::tip::{tip, wider};
use crate::Tone;
use crate::basis::tiny;
use crate::theme::colors;
use crate::tokens::{height, space, text, width};

#[derive(IntoElement)]
pub struct Tag {
    word: SharedString,
    tone: Tone,
}

pub fn tag(word: impl Into<SharedString>) -> Tag {
    Tag {
        word: word.into(),
        tone: Tone::Dim,
    }
}

impl Tag {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Tag {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let most = width::tag();
        let cut = wider(&self.word, text::tiny(), most - space::ROW * 2., window);
        let c = colors(cx);
        div()
            .id(self.word.clone())
            .test_support()
            .flex()
            .flex_none()
            .items_center()
            .h(height::tag())
            .max_w(most)
            .px(space::ROW)
            .rounded_full()
            .bg(match self.tone {
                Tone::Ink | Tone::Dim | Tone::Faint => c.at,
                tone => tone.color(cx).opacity(0.12),
            })
            .when(cut, |d| d.tooltip(tip(self.word.clone())))
            .child(tiny(self.word).tone(self.tone))
    }
}
