//! What every component is made of: text, icons, surfaces and the lines things stand in.

pub mod anchors;
mod appear;
mod badge;
mod focus;
mod ground;
mod hold;
pub mod icon;
mod keyboard;
mod scroll;
mod sight;
mod surface;
mod target;
mod text;
mod tip;
mod turn;

pub use anchors::anchor;
pub use appear::appear;
pub use badge::{Badge, badge_of, initial};
pub(crate) use focus::{focus_of, ring, unfocused};
pub use focus::{ring_inside, unselecting};
pub(crate) use ground::still;
pub use ground::{Backdrop, Ground, Mist, Over, Zones, ground, mist};
pub use hold::{give_back, held, hold, last_hold};
pub use icon::{Icon, Spinner, spinner, spinner_in};
pub(crate) use keyboard::{KEYS, init};
pub use keyboard::{ListKeys, filter_keys, list_keys, on_escape, section_keys, walks};
pub use scroll::{List, Scroll, brings, list, scroll};
pub(crate) use sight::{brought, inside};
pub use surface::{On, column, divider, panel, raised, row, surface};
pub(crate) use surface::{edged, fills, shade};
pub use target::{Found, Press, press, target, targets};
pub use text::{Text, body, code, heading, small, tiny, title};
pub(crate) use text::{count, whole};
pub(crate) use tip::long;
pub use tip::tip;
pub(crate) use turn::turn;
