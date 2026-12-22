// Moved from gpui-component 0.9.0, `diff/mod.rs` (Apache-2.0, see `LICENSE-gpui-component.txt`).
//! A file's old and new text, side by side or as one column. Parse a patch into a `File` off the UI
//! thread, keep a `State` that shows it and draw a `Diff` of that state.

mod file;
mod find;
mod keys;
mod marks;
mod parse;
mod rows;
mod selection;
mod state;
#[cfg(test)]
mod tests;
mod view;

pub use file::File;
pub(crate) use keys::init;
pub use parse::ParseError;
pub use state::{Pressed, State};
pub use view::{Diff, diff};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Hash)]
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
