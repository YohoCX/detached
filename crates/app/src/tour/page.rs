//! The Help page in Settings: restart the welcome tour or inspect What's new guides.

use gpui_kit::{AnyView, App, AppContext, Context, IntoElement, ParentElement, Render, Window};

use ui::page::{button, card, item, layout, primary};

use super::{CURRENT_VERSION, start_welcome, start_whats_new, whats_new_guides};

pub(super) fn page(_: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|_| HelpPage).into()
}

struct HelpPage;

impl Render for HelpPage {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let welcome = item(
            "Welcome tour",
            Some(
                "Walk through repositories, sessions, missions, chat, pickers, and screens.".into(),
            ),
            cx,
        )
        .child(primary(
            "tour.settings.welcome",
            "Show welcome tour",
            true,
            cx,
            |_, window, cx| start_welcome(window, cx),
        ));

        let whats_new_count = whats_new_guides(cx, None).len();
        let whats_new_detail = format!("Highlights for Detached {CURRENT_VERSION}.");
        let whats_new = item("What's new", Some(whats_new_detail.into()), cx).child(button(
            "tour.settings.whatsNew",
            "What's new",
            whats_new_count > 0,
            cx,
            |_, window, cx| start_whats_new(window, cx),
        ));

        layout(
            "tour.settings",
            "Help",
            "Interactive tours over Detached's interface.",
            None,
            cx,
        )
        .child(card(Some("Guided tours"), None, [welcome, whats_new], cx))
    }
}
