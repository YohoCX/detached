//! What stands over the box while it is so: a limit that is out, an agent that stopped or has a
//! newer version.

use gpui_kit::{AnyElement, Context, IntoElement};
use kit::Tone;
use kit::controls::{Button, button};
use kit::patterns::{banner, happened};

use super::ChatView;

impl ChatView {
    pub(super) fn standing(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let chat = self.session.read(cx);
        let provider = chat.provider;
        if chat.can_restart(cx) {
            return Some(
                happened("chat.stopped", "The agent stopped")
                    .tone(Tone::Bad)
                    .action(restart("chat.restart", cx))
                    .into_any_element(),
            );
        }
        if self.was_cut(cx) {
            let go = button("chat.goOn", "Go on").on_click(cx.listener(|this, _, window, cx| {
                this.give("Go on from where you stopped.".into(), cx);
                this.focus(window, cx);
            }));
            return Some(
                happened("chat.cut", "The app closed before the agent was done")
                    .action(go)
                    .into_any_element(),
            );
        }
        let s = chat.current()?.read(cx);
        if let Some(until) = s.limited_until() {
            let until = crate::util::at(until as i64 / 1000, crate::util::now());
            let name = provider.short_name;
            let words =
                format!("{name}'s limit is out until {until}. The mission goes on by itself then.");
            return Some(
                banner("chat.limited", words)
                    .tone(Tone::Waits)
                    .into_any_element(),
            );
        }
        let newer = s.newer()?;
        let name = provider.short_name;
        Some(match s.renewing() {
            true => happened(
                "chat.newer",
                format!("{name} {newer} starts when this turn ends"),
            )
            .into_any_element(),
            false => happened("chat.newer", format!("{name} {newer} is ready"))
                .action(restart("chat.renew", cx))
                .into_any_element(),
        })
    }
}

fn restart(id: &'static str, cx: &Context<ChatView>) -> Button {
    button(id, "Restart").on_click(cx.listener(|this, _, window, cx| {
        crate::chat::restart(&this.session, cx);
        this.focus(window, cx);
    }))
}
