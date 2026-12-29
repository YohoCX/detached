//! Finding words in a diff.

use std::sync::Arc;

use gpui_kit::{App, Context, Pixels, point, px};
use regex::Regex;
use unicode_width::UnicodeWidthStr;

use super::{
    File, Mode, Side, State,
    rows::{Row, rows},
};
use crate::find::{AROUND, Searched};

/// A place in what a line shows. An unchanged line has its places once, on the new side.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub struct Place {
    pub row: usize,
    pub side: Side,
    ix: usize,
    pub start: usize,
    pub end: usize,
}

impl Searched for State {
    type Text = (File, Mode);
    type Place = Place;

    fn searched(&self, _: &App) -> (File, Mode) {
        (self.file.clone(), self.mode)
    }

    fn is_current(&self, text: &(File, Mode), _: &App) -> bool {
        Arc::ptr_eq(&text.0.0, &self.file.0) && text.1 == self.mode
    }

    fn places((file, mode): &(File, Mode), words: &Regex) -> Vec<Place> {
        let mut places = Vec::new();
        for (row, content) in rows(file, *mode).into_iter().enumerate() {
            let Row::Code(pair, _) = content else {
                continue;
            };
            for side in [Side::Old, Side::New] {
                let Some(ix) = pair.on(side) else { continue };
                if side == Side::New || pair.changed {
                    let found = words.find_iter(&file.line(side, ix).shown);
                    places.extend(found.map(|found| Place {
                        row,
                        side,
                        ix,
                        start: found.start(),
                        end: found.end(),
                    }));
                }
            }
        }
        places
    }

    fn selected_words(&self, cx: &App) -> String {
        self.selected_text(cx)
    }

    /// The reader is at the last place while it is in view, and at the top otherwise.
    fn is_ahead(&self, place: &Place, last: Option<&Place>, past: bool) -> bool {
        let view = self.list.viewport_bounds();
        let in_view = |last: &&Place| {
            let bounds = self.list.bounds_for_item(last.row);
            bounds.is_some_and(|bounds| bounds.intersects(&view))
        };
        match last.filter(in_view) {
            Some(last) if past => place > last,
            Some(last) => place >= last,
            None => place.row >= self.list.logical_scroll_top().item_ix,
        }
    }

    fn go_to(&mut self, place: &Place, cx: &mut Context<Self>) {
        let last = self.rows.len().saturating_sub(1);
        let (above, below) = (place.row.saturating_sub(AROUND), place.row + AROUND);
        for row in [above, below.min(last), place.row] {
            self.list.scroll_to_reveal_item(row);
        }
        if self.mode == Mode::Unified {
            let (shown, cut) = self.file.line(place.side, place.ix).drawn();
            let clamp = |at: usize| match cut {
                Some(cut) if at > cut => shown.len(),
                _ => at,
            };
            let [from, to] = [place.start, place.end].map(|at| self.along_to(&shown[..clamp(at)]));
            let (left, width) = (-self.along.offset().x, self.along.bounds().size.width);
            // The numbers take some of the width.
            if from < left || to > left + width * 0.7 {
                let left = (from - width * 0.3).max(px(0.));
                self.along.set_offset(point(-left, px(0.)));
            }
        }
        cx.notify();
    }
}

impl State {
    /// How wide `text` is, as every letter of the code is as wide as another.
    fn along_to(&self, text: &str) -> Pixels {
        let widest = self.file.0.widest.width().max(1);
        self.widest * (text.width() as f32 / widest as f32)
    }
}
