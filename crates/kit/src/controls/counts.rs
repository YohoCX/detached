//! How many lines were added and removed.

use gpui_kit::{App, IntoElement, ParentElement, RenderOnce, Styled, Window, div};

use crate::Tone;
use crate::basis::{count, row};
use crate::tokens::{space, width};

#[derive(IntoElement)]
pub struct Counts {
    added: usize,
    removed: usize,
    columns: bool,
}

pub fn counts(added: usize, removed: usize) -> Counts {
    Counts {
        added,
        removed,
        columns: false,
    }
}

impl Counts {
    /// In even columns, for one of many rows.
    pub fn columns(mut self) -> Self {
        self.columns = true;
        self
    }
}

impl RenderOnce for Counts {
    fn render(self, _: &mut Window, _: &mut App) -> impl IntoElement {
        let of =
            |n: usize, sign: &str, tone| (n > 0).then(|| count(format!("{sign}{n}")).tone(tone));
        let (added, removed) = (
            of(self.added, "+", Tone::Good),
            of(self.removed, "\u{2212}", Tone::Bad),
        );
        let line = row().flex_none();
        match self.columns {
            true => {
                let col = |el| {
                    div()
                        .flex()
                        .flex_none()
                        .justify_end()
                        .min_w(width::count())
                        .children(el)
                };
                line.gap(space::XS).child(col(added)).child(col(removed))
            }
            false => line.gap(space::SM).children(added).children(removed),
        }
    }
}
