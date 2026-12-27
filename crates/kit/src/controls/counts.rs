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
        match self.columns {
            true => {
                // Down to its number where the row is narrow.
                let col = |n: usize, el| {
                    let room = width::letters(n.to_string().len() + 1);
                    let col = div().flex().justify_end().w(width::count().max(room));
                    col.children(el)
                };
                row()
                    .gap(space::XS)
                    .child(col(self.added, added))
                    .child(col(self.removed, removed))
            }
            false => row().flex_none().children(added).children(removed),
        }
    }
}
