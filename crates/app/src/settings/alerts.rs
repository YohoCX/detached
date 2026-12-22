//! Alerts: what Detached tells while it is in the background.

use gpui_kit::{AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Window};
use kernel::ui_state;
use kit::controls::segmented;
use kit::patterns::{setting, settings, settings_page};
use serde::{Deserialize, Serialize};

const KEY: &str = "alerts.tell";
/// What 0.10 kept: whether a wait shows in the background.
const BEFORE: &str = "waiting.desktopAlerts";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tell {
    Needed,
    Done,
    Never,
}

const TELLS: [(Tell, &str); 3] = [
    (Tell::Needed, "When I am needed"),
    (Tell::Done, "Also when done"),
    (Tell::Never, "Never"),
];

pub fn tell(cx: &App) -> Tell {
    ui_state::get(KEY, cx).unwrap_or_else(|| match ui_state::get(BEFORE, cx) {
        Some(false) => Tell::Never,
        _ => Tell::Done,
    })
}

struct Page;

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| Page).into()
}

impl Render for Page {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = tell(cx);
        let choice = segmented("settings.tell", "Tell me", TELLS.map(|t| t.1))
            .picked(TELLS.iter().position(|t| t.0 == now).unwrap_or(0))
            .on_pick(cx.processor(|_, n: usize, _, cx| {
                ui_state::set(KEY, TELLS[n].0, cx);
                cx.defer(crate::shell::popups::waiting_hud::refresh);
                cx.notify();
            }));
        settings_page("settings.alerts", "Alerts", []).child(
            settings().child(
                setting("settings.alert", "Tell me")
                    .about("While Detached is in the background")
                    .control(choice),
            ),
        )
    }
}
