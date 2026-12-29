//! A new mission's talk until its worktrees are there: what was written, and how it goes.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    Context, Div, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, div,
};
use kernel::calls::ChatAction;
use kernel::chat::Preparing;
use kit::Tone;
use kit::basis::column;
use kit::controls::button;
use kit::patterns::happened;
use kit::tokens::{space, width};

use super::ChatView;
use super::outgoing::on_its_way;

impl ChatView {
    pub(super) fn preparing(
        &self,
        preparing: &Preparing,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let said = preparing.messages.iter().enumerate().map(|(i, held)| {
            let files: Vec<_> = held.chips.iter().map(|c| c.name.as_str()).collect();
            let said = on_its_way(("chat.held", i), held.text.clone(), files.join(", "));
            div().flex().justify_end().child(said)
        });
        let on_way = self.on_way(cx).into_iter().enumerate();
        let on_way: Vec<_> = on_way
            .map(|(i, entry)| self.outgoing_row(i, &entry, cx))
            .collect();
        let names = preparing.repos.join(", ");
        let online = crate::chat::connected(self.session.read(cx), cx);
        let line = match &preparing.error {
            None => happened("chat.preparing", format!("Preparing {names}")),
            Some(error) => happened(
                "chat.preparing",
                format!("Could not prepare {names}: {error}"),
            )
            .tone(Tone::Bad)
            .action(
                button("chat.prepare", "Try again")
                    .grey((!online).then_some("The machine is not connected"))
                    .on_click(cx.listener(|this, _, _, cx| {
                        crate::chat::command(&this.session, ChatAction::Prepare, cx)
                    })),
            ),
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
            .px(space::MD)
            .pt(space::XL)
            .child(talk.children(said).children(on_way).child(line))
    }
}
