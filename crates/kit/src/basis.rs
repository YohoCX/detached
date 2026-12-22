//! What every component is made of: text, icons, surfaces and the lines things stand in.

mod hold;
pub mod icon;
mod scroll;
mod surface;
mod text;

pub use hold::hold;
pub use icon::{Icon, spinner};
pub use scroll::{List, Scroll, list, scroll};
pub use surface::{column, divider, panel, raised, row, surface};
pub use text::{Text, body, code, heading, small, tiny, title};
