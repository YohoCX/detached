//! What other verticals and tests call on `council`.

use gpui_kit::{App, AppContext, Window};
use ui::screen::{self, Screen};

pub use super::live::{Prefill, open_form};
pub(crate) use super::task::{open as show_finding, round_doc};
use crate::dock;

pub const SCREEN_ID: &str = "council.screen";

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        SCREEN_ID,
        |cx| {
            let state = cx.new(super::CouncilScreenState::new);
            let all_state = state.clone();
            let find_state = state.clone();
            let detail_state = state.clone();
            let refresh_state = state.clone();
            let stats_state = state.clone();
            Screen::new(SCREEN_ID, "Council")
                .action("panel.council")
                .empty("No imported rounds.")
                .open_label("Open task")
                .section("Tasks", move |cx| all_state.read(cx).rows(false, cx))
                .section("Findings", move |cx| find_state.read(cx).rows(true, cx))
                .detail(move |row, _, cx| detail_state.read(cx).detail(&row.id, cx))
                .screen_key("r", "Refresh", move |_, cx| {
                    refresh_state.update(cx, |s, cx| s.refresh(cx));
                })
                .screen_key("s", "Stats", move |window, cx| {
                    if let Some(repo) = stats_state.read(cx).repos.first().cloned() {
                        ui::overlay::close(window, cx);
                        super::stats::open(&repo, cx);
                    }
                })
                .open_tab("Open as tab", |window, cx| {
                    ui::overlay::close(window, cx);
                    dock::open("council", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
