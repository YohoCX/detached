//! What other verticals call on `today`.

use gpui_kit::{App, AppContext, Window};
use kit::basis::Icon;

pub use super::first::welcome;
pub(crate) use super::needs::{count, next};
use super::page::Today;
pub(crate) use super::state::{MissionState, mission_state};
use crate::pages::{self, Badge, PageSpec, Place, Work};

pub(super) fn page() -> PageSpec {
    PageSpec {
        id: pages::TODAY.into(),
        title: "Today".into(),
        icon: Icon::Today,
        place: Place::Menu(10),
        badge: Some(|cx| Some(count(cx)).filter(|n| *n > 0).map(Badge::Count)),
        view: |_, window, cx| cx.new(|cx| Today::new(window, cx)).into(),
        whole: false,
        floats: false,
    }
}

/// Today with the field ready to write in.
pub(crate) fn new_mission(window: &mut Window, cx: &mut App) {
    pages::new_work(Work::default(), window, cx);
}
