//! A signal: something waits, runs, went well or badly, or is quiet.

use gpui_kit::{
    App, Div, InteractiveElement, IntoElement, ParentElement, RenderOnce, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};

use super::tip;
use crate::Tone;
use crate::basis::{row, small, spinner};
use crate::tokens::{DOT, ICON, space};

#[derive(IntoElement)]
pub struct Dot {
    tone: Tone,
    word: SharedString,
    worded: bool,
}

/// Alone it reads `word` out and shows it under the pointer. What runs turns; what is quiet
/// (`Tone::Dim`) is hollow.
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
    let color = tone.color(cx);
    let mark = div().size(DOT).rounded_full();
    let mark = match tone {
        Tone::Runs => spinner(color).into_any_element(),
        Tone::Dim => mark.border_1().border_color(color).into_any_element(),
        _ => mark.bg(color).into_any_element(),
    };
    (div().flex().flex_none().items_center().justify_center())
        .size(ICON)
        .child(mark)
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
    }
}
