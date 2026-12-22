//! What each part of a text is, by its language's grammar, and the color it gets.

mod colors;
mod editor;
mod grammar;
mod injections;
mod language;
mod syntax;
#[cfg(test)]
mod tests;

pub use colors::{Colors, Styles, flatten};
pub use editor::factory;
pub use language::Language;
pub(crate) use syntax::Capture;
pub use syntax::Syntax;
