use detached_core::sessions::tasks::{Edit, Item, Task};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task as Job, Window, div,
    prelude::FluentBuilder, px,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;

use super::section_label;
use crate::chat;
use crate::ui::key_hints::{HintChange, HintClick};
use crate::ui::{self, Icon, space, text, theme};

pub(super) struct TaskList {
    scope: Scope,
    session: String,
    tasks: Interest<Tasks>,
    input: Entity<InputState>,
    _enter: Subscription,
}

impl TaskList {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let w = Workspace::get(cx);
        let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Add a task…"));
        let _enter = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, w, cx| {
            let title = input.read(cx).value().trim().to_owned();
            if !matches!(e, InputEvent::PressEnter { .. }) || title.is_empty() {
                return;
            }
            input.update(cx, |i, cx| i.set_value("", w, cx));
            let add = Item {
                title: Some(title.clone()),
                ..Item::default()
            };
            let saved = this.edit(vec![add], vec![], cx);
            let input = input.clone();
            cx.spawn_in(w, async move |_, cx| {
                if !saved.await {
                    _ = cx.update(|w, cx| {
                        input.update(cx, |i, cx| {
                            if i.value().is_empty() {
                                i.set_value(title, w, cx);
                            }
                        })
                    });
                }
            })
            .detach();
        });
        Self {
            tasks: Interest::view(tasks::get(cx, scope.clone()), cx),
            scope,
            session,
            input,
            _enter,
        }
    }

    /// Whether it saved; a failure is said.
    fn edit(&self, items: Vec<Item>, remove: Vec<u32>, cx: &mut Context<Self>) -> Job<bool> {
        let edit = Edit { items, remove };
        let done = tasks::edit(cx, self.scope.clone(), self.session.clone(), edit);
        cx.spawn(async move |_, cx| match done.await {
            Ok(()) => true,
            Err(e) => {
                cx.update(|cx| chat::say(e, cx));
                false
            }
        })
    }

    fn row(&self, task: &Task, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let id = task.id;
        let by = task.by.as_deref().map(|by| {
            let shown = match by.strip_prefix("loop:") {
                Some(plan) => format!("loop {}", plan.chars().take(6).collect::<String>()),
                None => chat::name_of(by, cx),
            };
            (shown, by.to_owned())
        });
        div()
            .id(SharedString::from(format!("tasks.row.{id}")))
            .test_support()
            .aria_label(task.title.clone())
            .group(ui::HOVER)
            .flex()
            .items_center()
            .gap(space::SM)
            .py(space::XXS)
            .child(
                Checkbox::new(SharedString::from(format!("tasks.check.{id}")))
                    .checked(task.done)
                    .on_hint_change(
                        true,
                        cx.listener(move |this, done: &bool, _, cx| {
                            let tick = Item {
                                id: Some(id),
                                done: Some(*done),
                                ..Item::default()
                            };
                            this.edit(vec![tick], vec![], cx).detach();
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(if task.done { t.muted } else { t.fg })
                    .when(task.done, |d| d.line_through())
                    .child(task.title.clone()),
            )
            .children(by.map(|(shown, by)| {
                div()
                    .id(SharedString::from(format!("tasks.by.{id}")))
                    .test_support()
                    .aria_label(shown.clone())
                    .aria_description(by)
                    .flex_none()
                    .max_w(px(160.))
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(shown)
            }))
            .child(
                ui::hover_button(
                    SharedString::from(format!("tasks.remove.{id}")),
                    Icon::Close.size(px(12.)),
                    "Remove task",
                    cx,
                )
                .test_support()
                .on_hint_click(
                    cx.listener(move |this, _, _, cx| this.edit(vec![], vec![id], cx).detach()),
                ),
            )
    }
}

impl Render for TaskList {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let list = self
            .tasks
            .read(cx)
            .value
            .as_ref()
            .and_then(|all| all.get(&self.session))
            .cloned()
            .unwrap_or_default();
        let progress = (!list.is_empty()).then(|| {
            let done = list.iter().filter(|t| t.done).count();
            let progress = format!("{done}/{}", list.len());
            div()
                .id("tasks.progress")
                .test_support()
                .aria_label(progress.clone())
                .text_size(text::label())
                .text_color(theme(cx).muted)
                .child(progress)
        });
        let rows: Vec<_> = list.iter().map(|task| self.row(task, cx)).collect();
        div()
            .id("tasks")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XS)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(section_label("tasks.label", "Tasks", cx))
                    .children(progress),
            )
            .children(rows)
            .child(ui::input(&self.input, cx).id("tasks.add"))
    }
}
