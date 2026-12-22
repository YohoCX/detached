use std::path::Path;

use detached_core::backend::{Past, Piece};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Context, Div, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
    px,
};
use kernel::calls::ChatAction;
use kit::controls::button;
use kit::patterns::happened;
use ui::key_hints::HintClick;
use ui::theme::chat as size;
use ui::{self, space, text, theme};

use super::super::ChatView;
use crate::util::{age, now};

/// Past conversations an empty chat offers.
const PAST: usize = 5;

impl ChatView {
    /// Over the last `/clear`, which folds what came before it.
    pub(super) fn divider(&self, cut: usize) -> AnyElement {
        let open = self.earlier == Some(cut);
        let me = self.me.clone();
        let action = if open { "Hide earlier" } else { "Show earlier" };
        let action = button("chat.earlier", action)
            .quiet()
            .on_click(move |_, _, cx| {
                _ = me.update(cx, |v, cx| {
                    v.earlier = (!open).then_some(cut);
                    v.transcript = None;
                    cx.notify();
                })
            });
        div()
            .when(open, |d| d.pt(kit::tokens::space::LG))
            .child(happened("chat.fresh", "Fresh start").action(action))
            .into_any_element()
    }

    pub(in crate::chat::view) fn row(
        &self,
        i: usize,
        label: impl Into<SharedString>,
    ) -> ObservedElement<Stateful<Div>> {
        div()
            .id(("chat.item", i))
            .test_support()
            .aria_label(label)
            .w_full()
            .min_w_0()
    }

    /// Shortcuts and recent conversations under the composer of an empty chat.
    pub(in crate::chat::view) fn empty(&self, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let s = self.session.read(cx);
        let enabled = kernel::chat::provider_config_in(s.scope(), cx).shows(s.provider);
        if !enabled && s.current().is_none() {
            let provider = s.provider;
            let scope = crate::chat::route(s.scope(), cx).filter(|scope| scope.is_connected());
            return div()
                .id("chat.empty")
                .test_support()
                .flex()
                .flex_col()
                .items_start()
                .gap(space::SM)
                .child(format!("{} is disabled on this device.", provider.name))
                .map(|p| match scope {
                    Some(scope) => p.child(
                        ui::button(
                            "chat.configureProvider",
                            format!("Configure {}", provider.name),
                            cx,
                        )
                        .test_support()
                        .role(Role::Button)
                        .tab_index(0)
                        .on_hint_click(move |_, window, cx| {
                            crate::settings::open_agent(scope.clone(), provider.id, window, cx)
                        }),
                    ),
                    None => p.child("Reconnect to the host to configure this provider."),
                })
                .into_any_element();
        }
        let past = self
            .past
            .iter()
            .flat_map(|(_, p)| p.read(cx).value.iter().flatten());
        let mut past: Vec<&Past> = past
            .filter(|p| enabled && p.owned && !p.archived())
            .collect();
        past.sort_by_key(|p| std::cmp::Reverse(p.modified));
        let rows: Vec<_> = past
            .into_iter()
            .take(PAST)
            .enumerate()
            .map(|(i, p)| {
                let (cwd, id, provider) = (s.repo.clone(), p.id.clone(), s.provider);
                ui::row(("chat.past", i), false, cx)
                    .test_support()
                    .aria_label(SharedString::from(p.title.clone()))
                    .h(theme::scale(px(28.)))
                    .on_hint_click(cx.listener(move |this, _, window, cx| {
                        let chat = this.session.read(cx);
                        if chat.is_mirror()
                            || !Path::new(&cwd).is_dir()
                            || crate::chat::session::has_draft(&this.session, cx)
                            || !chat.is_new(cx)
                            || crate::chat::open(cx)
                                .iter()
                                .any(|(.., s)| s.read(cx).shows(&id, cx))
                        {
                            crate::chat::resume(cwd.clone(), provider, id.clone(), cx);
                        } else if crate::chat::provider_config(cx).shows(provider) {
                            let id = id.clone();
                            this.session
                                .update(cx, |s, cx| s.open_past(provider, id, cx));
                            this.focus(window, cx);
                        }
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(p.title.clone()))
                    .child(
                        div()
                            .flex_none()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(age(now() - p.modified as i64 / 1000)),
                    )
            })
            .collect();
        let recent = (!rows.is_empty()).then(|| {
            div()
                .flex()
                .flex_col()
                .w_full()
                .pt(space::XL)
                .child(
                    div()
                        .px(space::MD)
                        .pb(space::XS)
                        .text_size(text::label())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.muted)
                        .child("Recent conversations"),
                )
                .children(rows)
        });
        div()
            .id("chat.empty")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_center()
                    .gap(space::LG)
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(hint("/", "commands", cx))
                    .child(hint("@", "files", cx))
                    .child(hint("Enter", "sends", cx))
                    .child(hint("Shift Enter", "new line", cx)),
            )
            .children(recent)
            .into_any_element()
    }

    pub(in crate::chat::view) fn footer(&self, cx: &App) -> Option<AnyElement> {
        let t = theme(cx);
        let chat = self.session.read(cx);
        let s = chat.current().map(|s| s.read(cx))?;
        if s.tasks.is_empty() {
            return None;
        }
        let stops = crate::chat::connected(chat, cx) && !s.lacks.contains(&Piece::StopTask);
        let tasks = s.tasks.iter().enumerate().map(|(i, task)| {
            let (chat, entry, id) = (
                self.session.clone(),
                s.entry_id().to_owned(),
                task.id.clone(),
            );
            div()
                .id(("chat.task", i))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "Background: {}",
                    task.description
                )))
                .flex()
                .items_center()
                .gap(space::MD)
                .h(size::control())
                .overflow_hidden()
                .text_size(text::small())
                .child(ui::icon_slot(ui::spinner(t.muted)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(t.muted)
                        .child(task.description.clone()),
                )
                .when(stops, |d| {
                    d.child(
                        ui::button(("chat.task.stop", i), "Stop", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                crate::chat::command(
                                    &chat,
                                    ChatAction::StopTask {
                                        entry: entry.clone(),
                                        task: id.clone(),
                                    },
                                    cx,
                                );
                            }),
                    )
                })
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .children(tasks)
                .into_any_element(),
        )
    }
}

fn hint(key: &'static str, what: &'static str, cx: &App) -> Div {
    div()
        .flex()
        .items_center()
        .gap(space::XS)
        .child(ui::kbd(key, cx))
        .child(what)
}
