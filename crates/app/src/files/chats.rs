use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, InteractiveElement, IntoElement, ParentElement, Role, StatefulInteractiveElement, Styled,
    div,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use crate::ui::key_hints::HintClick;
use crate::ui::{self, GAP, Icon, text, theme};
use crate::{chat, dock};

pub(super) fn list(chats: Vec<chat::SessionChat>, cx: &App) -> impl IntoElement + use<> {
    let workspace = Workspace::get(cx);
    let rows = chats.into_iter().enumerate().map(|(i, item)| {
        let (title, state) = (item.title(cx), item.state(cx));
        let doc = Doc::Chat {
            repo: item.tab.repo.clone(),
            n: item.tab.n,
        };
        let selected = !item.past_only && workspace.shown() == Some(&doc);
        ui::row(("tree.chats.row", i), selected, cx)
            .test_support()
            .role(Role::Button)
            .aria_selected(selected)
            .aria_label(title.clone())
            .aria_description(format!("{state:?} · {}", item.tab.place))
            .flex_none()
            .py(GAP / 3.)
            .text_size(text::small())
            .child(div().flex_none().child(chat::state_icon(state, cx)))
            .child(div().min_w_0().truncate().child(title))
            .on_hint_click(move |_, _, cx| item.open(cx))
    });
    div()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .px(GAP / 2.)
        .child(
            ui::row("tree.chats.new", false, cx)
                .test_support()
                .role(Role::Button)
                .aria_label("New chat")
                .flex_none()
                .py(GAP / 3.)
                .text_size(text::small())
                .child(Icon::Plus.size(theme::control::SMALL_ICON))
                .child("New chat")
                .on_hint_click(|_, w, cx| chat::choose_chat(w, cx)),
        )
        .child(
            div()
                .id("tree.chats.list")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .children(rows),
        )
        .child(
            ui::quiet_button("tree.chats.all", "All chats…", cx)
                .test_support()
                .role(Role::Button)
                .on_hint_click(|_, w, cx| dock::open("chats", w, cx)),
        )
}
