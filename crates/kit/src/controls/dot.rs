//! A signal: something waits, runs, went well or badly, or is quiet.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::tip;
use crate::Tone;
use crate::basis::{row, small};
use crate::tokens::{DOT, ICON_SMALL, space};

#[derive(IntoElement)]
pub struct Dot {
    tone: Tone,
    word: SharedString,
    worded: bool,
}

/// Alone it reads `word` out and shows it under the pointer.
pub fn dot(tone: Tone, word: impl Into<SharedString>) -> Dot {
    Dot {
        tone,
        word: word.into(),
        worded: false,
    }
}

impl Dot {
    /// With its word beside it.
    pub fn worded(mut self) -> Self {
        self.worded = true;
        self
    }
}

/// The signal without its word.
pub(crate) fn signal(tone: Tone, cx: &App) -> Div {
    let color = match tone {
        Tone::Dim => Tone::Faint.color(cx),
        tone => tone.color(cx),
    };
    (div().flex().flex_none().items_center().justify_center())
        .size(ICON_SMALL)
        .child(div().size(DOT).rounded_full().bg(color))
}

impl RenderOnce for Dot {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let mark = signal(self.tone, cx);
        row()
            .gap(space::XS)
            .id(self.word.clone())
            .child(mark)
            .map(|d| match self.worded {
                true => d.child(small(self.word).tone(self.tone)),
                false => (d.flex_none().role(Role::Image))
                    .aria_label(self.word.clone())
                    .tooltip(tip(self.word)),
            })
            .test_support()
    }
}
