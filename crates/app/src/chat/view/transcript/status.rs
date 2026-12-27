use std::path::Path;

use detached_core::backend::{Past, Piece};
use gpui_kit::base::{ObservedElement, TestSupportExt};
use gpui_kit::{
    AnyElement, App, Context, Div, InteractiveElement, IntoElement, ParentElement, SharedString,
    Stateful, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kit::Tone;
use kit::basis::{column, row, small, spinner_in};
use kit::controls::{button, keys};
use kit::patterns::{empty, happened, list_row, section};
use kit::tokens::{ICON_SMALL, space};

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
        let s = self.session.read(cx);
        let enabled = kernel::chat::provider_config_in(s.scope(), cx).shows(s.provider);
        if !enabled && s.current().is_none() {
            let provider = s.provider;
            let scope = crate::chat::route(s.scope(), cx).filter(|scope| scope.is_connected());
            let Some(scope) = scope else {
                let away = format!(
                    "{} is off on that machine, which is away",
                    provider.short_name
                );
                return empty(away).id("chat.empty").into_any_element();
            };
            let on =
                button("chat.configureProvider", "Turn it on").on_click(move |_, window, cx| {
                    crate::settings::open_agent(scope.clone(), provider.id, window, cx)
                });
            return empty(format!("{} is off", provider.short_name))
                .id("chat.empty")
                .button(on)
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
                list_row(("chat.past", i), p.title.clone())
                    .aside(age(now() - p.modified as i64 / 1000))
                    .on_click(cx.listener(move |this, _, window, cx| {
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
            })
            .collect();
        let recent =
            (!rows.is_empty()).then(|| section("chat.recent", "Recent conversations").rows(rows));
        column()
            .id("chat.empty")
            .test_support()
            .w_full()
            .gap(space::XL)
            .child(
                row()
                    .flex_wrap()
                    .justify_center()
                    .gap_x(space::LG)
                    .child(hint("/", "commands"))
                    .child(hint("@", "files"))
                    .child(hint("enter", "sends"))
                    .child(hint("shift-enter", "new line")),
            )
            .children(recent)
            .into_any_element()
    }

    pub(in crate::chat::view) fn footer(&self, cx: &App) -> Option<AnyElement> {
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
            let words = SharedString::from(format!("Background: {}", task.description));
            let stop = stops.then(|| {
                button(("chat.task.stop", i), "Stop")
                    .quiet()
                    .tip("Stops this command alone, the agent goes on")
                    .on_click(move |_, _, cx| {
                        let (entry, task) = (entry.clone(), id.clone());
                        crate::chat::command(&chat, ChatAction::StopTask { entry, task }, cx);
                    })
            });
            row()
                .id(("chat.task", i))
                .test_support()
                .aria_label(words)
                .gap(space::SM)
                .child(spinner_in(ICON_SMALL, Tone::Dim.color(cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(small(task.description.clone()).dim()),
                )
                .children(stop)
        });
        Some(column().gap(space::XS).children(tasks).into_any_element())
    }
}

fn hint(chord: &'static str, what: &'static str) -> Div {
    row()
        .flex_none()
        .max_w_full()
        .flex_wrap()
        .gap(space::ICON)
        .child(keys(chord))
        .child(small(what).dim())
}
