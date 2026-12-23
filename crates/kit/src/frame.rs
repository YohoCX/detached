//! The window itself: the menu on the left, the page beside it, the parts a page is split into.

mod bar;
mod closer;
mod hints;
mod split;
mod window;

pub use crate::basis::{Backdrop, Ground, Mist, Over, Zones, ground, mist};
pub(crate) use bar::buttons;
pub use bar::grab;
pub use closer::{closer, whole};
pub use hints::{KeyGroup, Labels, next_keys};
pub use split::{Split, split};
pub use window::{Frame, Rail, frame, narrow, rail};
