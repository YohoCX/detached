// Moved from gpui-component 0.9.0, `diff/mod.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! A file's old and new text, side by side or as one column. Parse a patch into a `File` off the UI
//! thread, keep a `State` that shows it and draw a `Diff` of that state.

mod file;
mod keys;
mod marks;
mod parse;
mod rows;
mod selection;
mod state;
#[cfg(test)]
mod tests;
mod view;

use gpui_kit::{Hsla, Pixels, SharedString};

pub use file::File;
pub use keys::init;
pub use parse::ParseError;
pub use state::{Pressed, State};
pub use view::{Diff, diff};

use crate::highlight;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Old,
    New,
}

impl Side {
    fn other(self) -> Self {
        match self {
            Self::Old => Self::New,
            Self::New => Self::Old,
        }
    }
}

/// A line of one side by its number there, from 1.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Line {
    pub side: Side,
    pub number: usize,
}

impl Line {
    pub fn new(side: Side, number: usize) -> Self {
        Self { side, number }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Old and new side by side; long lines wrap.
    Split,
    /// One column, deleted lines before the added ones; long lines scroll.
    Unified,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Colors {
    pub code: highlight::Colors,
    pub text: Hsla,
    /// Line numbers and notes about the text.
    pub dim: Hsla,
    pub background: Hsla,
    /// The edge between the sides and around what is under a line.
    pub edge: Hsla,
    pub selection: Hsla,
    /// Behind an added line, and behind the words added in it.
    pub added: Hsla,
    pub added_words: Hsla,
    pub removed: Hsla,
    pub removed_words: Hsla,
    /// Where one side has no line for the other's.
    pub absent: Hsla,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Metrics {
    pub font: SharedString,
    pub text: Pixels,
    pub line: Pixels,
    /// Between a number, a sign and the text.
    pub gap: Pixels,
}
