//! The window itself: the menu on the left, the page beside it, the parts a page is split into.

mod bar;
mod closer;
mod hints;
mod split;
mod window;

pub use crate::basis::{Backdrop, Ground, Mist, Over, Zones, ground, mist};
pub use bar::{
    Chrome, chrome, grab, lights, set_chrome, top_bar, top_line_center, traffic_light_position,
    window_buttons,
};
pub(crate) use bar::{buttons, lights_for, window_buttons_for};
pub use closer::{closer, whole};
pub use hints::{KeyGroup, Labels, next_keys};
pub use split::{Split, split, stretch};
pub use window::{Frame, Rail, frame, narrow, rail};
