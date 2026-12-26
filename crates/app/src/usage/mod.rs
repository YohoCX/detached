//! What the agents spent, a page and a tab of History, and the prices in Settings.

mod chart;
mod council;
mod format;
mod limits;
mod settings;
mod table;
mod view;

pub use council::open_council;
pub use format::{cost, cost_source};
pub(crate) use limits::{Left, left};
pub use view::{Machine, Picked, UsageView};

use gpui_kit::App;

pub fn register(cx: &mut App) {
    crate::dock::register_doc(cx, "council-stats", council::StatsDocs);
    crate::settings::register_page(
        cx,
        "usage",
        "Limits and prices",
        crate::settings::Group::Agents,
        settings::page,
    );
}
