//! How much of something is used, as a thin bar with a word.

use gpui_kit::base::Progress;
use gpui_kit::{
    App, ElementId, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, Styled, Window,
    div, relative,
};

use crate::Tone;
use crate::basis::{row, tiny};
use crate::theme::colors;
use crate::tokens::{METER, space, width};

#[derive(IntoElement)]
pub struct Meter {
    id: ElementId,
    word: SharedString,
    part: f32,
    tone: Tone,
    bar: Option<Pixels>,
}

/// `part` is from 0 to 1; `word` says it, such as "74% of a week".
pub fn meter(id: impl Into<ElementId>, word: impl Into<SharedString>, part: f32) -> Meter {
    Meter {
        id: id.into(),
        word: word.into(),
        part: part.clamp(0., 1.),
        tone: Tone::Dim,
        bar: Some(width::meter()),
    }
}

impl Meter {
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// Shrinks the bar to `available`, hiding it when too short to read.
    pub fn fit(mut self, available: Pixels) -> Self {
        self.bar = (available >= space::LG).then(|| available.min(width::meter()));
        self
    }
}

impl RenderOnce for Meter {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let bar = self.bar.map(|wide| {
            let used = div()
                .h_full()
                .w(relative(self.part))
                .rounded_full()
                .bg(self.tone.color(cx));
            Progress::new(self.id)
                .accessibility_label(self.word.clone())
                .value(self.part * 100.)
                .flex_none()
                .w(wide)
                .h(METER)
                .rounded_full()
                .bg(colors(cx).off)
                .child(used)
        });
        row()
            .flex_none()
            .children(bar)
            .child(tiny(self.word).tone(self.tone))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn bar_shrinks_and_hides_when_room_is_too_short(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            row()
                .child(meter("m.narrow", "18% left", 0.18).fit(px(40.)))
                .child(meter("m.gone", "18% left", 0.18).fit(px(12.)))
        });
        cx.update(|w, _| {
            assert_eq!(w.find("m.narrow").bounds().size.width, px(40.));
            assert!(w.try_find("m.gone").is_none());
        });
    }
}
