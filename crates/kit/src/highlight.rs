//! What each part of a text is, by its language's grammar, and the color it gets.

mod colors;
mod editor;
mod grammar;
mod injections;
mod language;
mod pairs;
mod syntax;
#[cfg(test)]
mod tests;

pub(crate) use colors::Colors;
pub use colors::{Styles, flatten};
pub use editor::factory;
pub(crate) use editor::make;
pub use language::Language;
pub(crate) use pairs::{closing, init};
pub(crate) use syntax::Capture;
pub use syntax::Syntax;
