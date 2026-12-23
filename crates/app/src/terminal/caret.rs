//! The terminal's bar cursor as the app's caret. It glides only after a key and within its line, so
//! a program that redraws does not send it flying.

use std::time::{Duration, Instant};

use gpui_kit::{Context, IntoElement, Pixels, Point, Size, Window};
use kit::caret::{GLIDE, Look, Place, caret};

use super::ghostty::{Cursor, Shape};
use super::session::Session;

/// How long after a key a move of the cursor still counts as its answer.
const ANSWER: Duration = Duration::from_millis(250);

#[derive(Default)]
pub struct Typing {
    pub last: Option<Instant>,
    row: usize,
}

impl Typing {
    fn glide(&mut self, row: usize, free: bool, now: Instant) -> Duration {
        let same = std::mem::replace(&mut self.row, row) == row;
        let typed = (self.last).is_some_and(|t| now.saturating_duration_since(t) < ANSWER);
        if same && typed && free {
            GLIDE
        } else {
            Duration::ZERO
        }
    }
}

impl Session {
    pub(super) fn caret(
        &mut self,
        cursor: Option<Cursor>,
        cell: Size<Pixels>,
        window: &Window,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let shown = cursor.filter(|c| {
            c.shape == Shape::Bar && self.focus.is_focused(window) && self.ime.text.is_empty()
        });
        let mode = self.mode();
        let free = !mode.alt_screen && !mode.synced;
        let row = cursor.map_or(self.grid.rows, |c| c.row);
        let look = Look {
            color: kit::colors(cx).t1,
            glide: (self.typing).glide(row, free, cx.background_executor().now()),
            fades: shown.is_some_and(|c| c.blinks),
        };
        let cols = self.grid.cols;
        caret(
            ("terminal.caret", cx.entity_id()),
            look,
            move |view, _, _| {
                shown.map(|c| Place {
                    offset: c.row * cols + c.col,
                    at: c.at(cell),
                    height: cell.height,
                    scroll: Point::default(),
                    view,
                })
            },
        )
    }
}
