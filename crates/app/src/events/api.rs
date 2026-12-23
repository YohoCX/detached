//! What other verticals and tests call on `events`.

use gpui_kit::{AnyView, App};

pub(crate) use super::rows::{opened, rows_with};

/// What the page shows over the log, and whether there is any of it.
pub struct Above {
    pub view: AnyView,
    pub any: fn(&App) -> bool,
}

/// The page with `above` over the log.
pub fn page_with(above: Above, cx: &mut App) -> AnyView {
    super::view(above, cx)
}
