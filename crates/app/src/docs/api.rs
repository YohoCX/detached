//! What other verticals and tests call on `docs`.

use detached_core::docs::Kind;
use gpui_kit::{App, AppContext, Window};
use ui::overlay;
use ui::screen::{self, Screen};

use crate::dock;

pub const SCREEN_ID: &str = "docs.screen";

pub fn toggle_screen(window: &mut Window, cx: &mut App) {
    screen::toggle_with(
        SCREEN_ID,
        |cx| {
            let state = cx.new(super::DocsScreenState::new);
            let all = state.clone();
            let index = state.clone();
            let plans = state.clone();
            let decisions = state.clone();
            let contracts = state.clone();
            let detail = state.clone();
            let refresh = state.clone();
            Screen::new(SCREEN_ID, "Docs")
                .action("panel.docs")
                .empty("No docs found.")
                .open_label("Open file")
                .section("All", move |cx| all.read(cx).rows(None, cx))
                .section("Index", move |cx| {
                    index.read(cx).rows(Some(Kind::Module), cx)
                })
                .section("Plans", move |cx| plans.read(cx).rows(Some(Kind::Plan), cx))
                .section("Decisions", move |cx| {
                    decisions.read(cx).rows(Some(Kind::Decision), cx)
                })
                .section("Contracts", move |cx| {
                    contracts.read(cx).rows(Some(Kind::Contract), cx)
                })
                .detail(move |row, _, cx| detail.read(cx).detail(&row.id, cx))
                .screen_key("r", "Refresh", move |_, cx| {
                    refresh.update(cx, |s, cx| s.refresh(cx));
                })
                .open_tab("Open as tab", |window, cx| {
                    overlay::close(window, cx);
                    dock::open("docs", window, cx);
                })
                .watch(&state)
        },
        window,
        cx,
    );
}
