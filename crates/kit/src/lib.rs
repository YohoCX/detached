//! What every screen of Detached is built from. Each layer knows only those before it: tokens and
//! theme, basis, controls, patterns, big views, frame.

pub mod basis;
pub mod caret;
pub mod controls;
pub mod frame;
pub mod gallery;
pub mod patterns;
#[cfg(test)]
mod stage;
pub mod theme;
pub mod tokens;

pub use theme::{Theme, Tone, colors, theme};
