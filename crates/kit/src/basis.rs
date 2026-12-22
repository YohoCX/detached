//! What every component is made of: text, icons, surfaces and the lines things stand in.

pub mod icon;
mod surface;
mod text;

pub use icon::{Icon, spinner};
pub use surface::{column, divider, panel, raised, row, sheet};
pub use text::{Text, body, code, heading, small, tiny, title};
