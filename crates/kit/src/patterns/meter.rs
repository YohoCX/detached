//! How much of something is used, as a thin bar with a word.

use gpui_kit::base::Progress;
use gpui_kit::{
    App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
    relative,
};

use crate::Tone;
use crate::basis::{row, tiny};
use crate::theme::colors;
use crate::tokens::{METER, width};

#[derive(IntoElement)]
pub struct Meter {
    id: ElementId,
    word: SharedString,
    part: f32,
    tone: Tone,
}

/// `part` is from 0 to 1; `word` says it, such as "74% of a week".
pub fn meter(id: impl Into<ElementId>, word: impl Into<SharedString>, part: f32) -> Meter {
    Meter {
        id: id.into(),
        word: word.into(),
        part: part.clamp(0., 1.),
        tone: Tone::Dim,
    }
}

impl Meter {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }
}

impl RenderOnce for Meter {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let used = div()
            .h_full()
            .w(relative(self.part))
            .rounded_full()
            .bg(self.tone.color(cx));
        let bar = Progress::new(self.id)
            .accessibility_label(self.word.clone())
            .value(self.part * 100.)
            .flex_none()
            .w(width::meter())
            .h(METER)
            .rounded_full()
            .bg(colors(cx).fill)
            .child(used);
        row().child(bar).child(tiny(self.word).tone(self.tone))
    }
}
