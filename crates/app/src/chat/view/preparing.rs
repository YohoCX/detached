//! A new mission's talk until its worktrees are there: what was written, and how it goes.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, Pixels,
    StatefulInteractiveElement, Styled, div,
};
use kernel::calls::ChatAction;
use kernel::chat::Preparing;
use kit::Tone;
use kit::basis::column;
use kit::controls::button;
use kit::patterns::{bubble, happened};
use kit::tokens::{space, width};

use super::ChatView;

impl ChatView {
    pub(super) fn preparing(
        &self,
        preparing: &Preparing,
        inset: Pixels,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let said = preparing.messages.iter().enumerate().map(|(i, held)| {
            let text = held.text.clone();
            let said = bubble(("chat.held", i), format!("You: {text}")).child(text);
            div().flex().justify_end().child(said)
        });
        let names = preparing.repos.join(", ");
        let line =
            match &preparing.error {
                None => happened("chat.preparing", format!("Preparing {names}")),
                Some(error) => happened(
                    "chat.preparing",
                    format!("Could not prepare {names}: {error}"),
                )
                .tone(Tone::Bad)
                .action(button("chat.prepare", "Try again").on_click(cx.listener(
                    |this, _, _, cx| crate::chat::command(&this.session, ChatAction::Prepare, cx),
                ))),
            };
        let talk: Div = column().w_full().max_w(width::chat()).gap(space::LG);
        div()
            .id("chat.preparing.talk")
            .test_support()
            .flex()
            .justify_center()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px(inset)
            .pt(space::XL)
            .child(talk.children(said).child(line))
    }
}
