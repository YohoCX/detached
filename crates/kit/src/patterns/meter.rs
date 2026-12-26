//! How much of something is used, as a thin bar with a word. The bar gives way where room is short.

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
            .min_w_0()
            .w(width::meter())
            .h(METER)
            .rounded_full()
            .bg(colors(cx).off)
            .child(used);
        let word = tiny(self.word).tone(self.tone);
        row().child(bar).child(div().flex_none().child(word))
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::base::test_support::texts;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, px};

    use super::*;
    use crate::basis::column;
    use crate::patterns::list_row;
    use crate::stage::stage;

    #[gpui_kit::test]
    fn the_bar_gives_way_to_the_name_of_its_row_and_to_its_own_word(cx: &mut TestAppContext) {
        let mut cx = stage(cx, |_, _| {
            let row = |bar, wide| {
                let row = list_row((bar, 0usize), "Invoices");
                div()
                    .w(px(wide))
                    .child(row.trailing(meter(bar, "18% left", 0.18)))
            };
            column().child(row("short", 230.)).child(row("whole", 500.))
        });
        cx.update(|w, _| {
            let bar = |id: &'static str| w.find(id).bounds().size.width;
            assert_eq!(bar("whole"), width::meter());
            assert!(bar("short") > px(40.), "{:?}", bar("short"));
            let word = texts(w).into_iter().find(|t| t.text() == "18% left");
            assert!(word.unwrap().bounds().right() <= px(230.));
        });
    }
}
