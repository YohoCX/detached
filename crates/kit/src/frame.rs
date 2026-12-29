//! The window itself: the line over it, the menu on the left, the page beside it, the parts a page is
//! split into.

mod bar;
mod closer;
mod edge;
mod hints;
mod split;
mod window;

pub use crate::basis::{Backdrop, Ground, Mist, Over, Zones, ground, mist, retry_picture};
pub use bar::{
    Bar, Chrome, bar, chrome, set_chrome, set_cross, top_line_center, traffic_light_position,
};
pub use closer::{closer, whole};
pub(crate) use edge::init;
pub use edge::inner_width;
pub use hints::{KeyGroup, Labels, next_keys};
pub use split::{Split, split, stretch};
pub use window::{Frame, Rail, frame, narrow, rail};
