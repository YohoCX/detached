//! A plan as rows: what is done, what runs now, what waits and what is stuck.

use gpui_kit::{
    App, ElementId, IntoElement, ParentElement, RenderOnce, SharedString, Styled, Window, div,
};

use super::{ListRow, list_row};
use crate::Tone;
use crate::basis::{Icon, row, spinner, tiny};
use crate::controls::signal;
use crate::tokens::ICON;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Done,
    Runs,
    Waits,
    Stuck,
}

/// A row that says how the step is; `under` takes what it is busy with or why it is stuck.
pub fn step(id: impl Into<ElementId>, title: impl Into<SharedString>, is: Step) -> ListRow {
    let (word, tone) = match is {
        Step::Done => ("Done", Tone::Dim),
        Step::Runs => ("Now", Tone::Runs),
        Step::Waits => ("Later", Tone::Dim),
        Step::Stuck => ("Stuck", Tone::Bad),
    };
    list_row(id, title)
        .leading(Mark(is))
        .trailing(tiny(word).tone(tone))
}

#[derive(IntoElement)]
struct Mark(Step);

impl RenderOnce for Mark {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let icon = |icon: Icon, tone: Tone| div().text_color(tone.color(cx)).child(icon);
        match self.0 {
            Step::Done => icon(Icon::Check, Tone::Good),
            Step::Runs => row()
                .justify_center()
                .size(ICON)
                .child(spinner(Tone::Runs.color(cx))),
            Step::Waits => signal(Tone::Dim, cx),
            Step::Stuck => icon(Icon::Warning, Tone::Bad),
        }
    }
}
