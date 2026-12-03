use detached_core::sessions::tasks::{Edit, Item, Task};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div,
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
            if matches!(e, InputEvent::PressEnter { .. }) && !title.is_empty() {
                input.update(cx, |i, cx| i.set_value("", w, cx));
                this.edit(
                    vec![Item {
                        title: Some(title),
                        ..Item::default()
                    }],
                    vec![],
                    cx,
                );
            }
        });
        Self {
            tasks: Interest::view(tasks::get(cx, scope.clone()), cx),
            scope,
            session,
            input,
            _enter,
        }
    }

    fn edit(&self, items: Vec<Item>, remove: Vec<u32>, cx: &mut Context<Self>) {
        let edit = Edit { items, remove };
        let done = tasks::edit(cx, self.scope.clone(), self.session.clone(), edit);
        cx.spawn(async move |_, cx| {
            if let Err(e) = done.await {
                cx.update(|cx| chat::say(e, cx));
            }
        })
        .detach();
    }

    fn row(&self, task: &Task, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let id = task.id;
        let by = task.by.as_deref().map(|by| match by.strip_prefix("loop:") {
            Some(_) => "plan loop",
            None => "worker",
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
                            this.edit(vec![tick], vec![], cx);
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
            .children(by.map(|by| {
                div()
                    .flex_none()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(by)
            }))
            .child(
                ui::hover_button(
                    SharedString::from(format!("tasks.remove.{id}")),
                    Icon::Close.size(px(12.)),
                    "Remove task",
                    cx,
                )
                .test_support()
                .on_hint_click(cx.listener(move |this, _, _, cx| this.edit(vec![], vec![id], cx))),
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
