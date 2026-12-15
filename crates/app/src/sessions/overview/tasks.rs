use detached_core::sessions::tasks::{Edit, Item, Task};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    SharedString, StatefulInteractiveElement, Styled, Subscription, Task as Job, Window, div,
    prelude::FluentBuilder, px, relative,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;

use super::section_label;
use crate::chat;
use ui::key_hints::{HintChange, HintClick};
use ui::{self, Icon, space, text, theme};

pub(super) struct TaskList {
    scope: Scope,
    session: String,
    tasks: Interest<Tasks>,
    input: Entity<InputState>,
    pending: Vec<PendingTask>,
    _enter: Subscription,
}

struct PendingTask {
    receipt: String,
    title: String,
    saving: bool,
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
            let receipt = detached_core::backend::random();
            this.pending.push(PendingTask {
                receipt: receipt.clone(),
                title,
                saving: false,
            });
            this.add(receipt, cx);
        });
        Self {
            tasks: Interest::view(tasks::get(cx, scope.clone()), cx),
            scope,
            session,
            input,
            pending: Vec::new(),
            _enter,
        }
    }

    fn add(&mut self, receipt: String, cx: &mut Context<Self>) {
        let Some(row) = self
            .pending
            .iter_mut()
            .find(|row| row.receipt == receipt && !row.saving)
        else {
            return;
        };
        row.saving = true;
        let add = Item {
            title: Some(row.title.clone()),
            receipt: Some(receipt.clone()),
            ..Item::default()
        };
        let saved = self.edit(vec![add], vec![], cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let saved = saved.await;
            _ = this.update(cx, |this, cx| {
                if saved {
                    this.pending.retain(|row| row.receipt != receipt);
                } else if let Some(row) = this.pending.iter_mut().find(|row| row.receipt == receipt)
                {
                    row.saving = false;
                }
                cx.notify();
            });
        })
        .detach();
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
            let t = theme(cx);
            let done = list.iter().filter(|t| t.done).count();
            let ratio = done as f32 / list.len() as f32;
            let progress = format!("{done}/{}", list.len());
            div()
                .flex()
                .items_center()
                .gap(space::SM)
                .child(
                    div()
                        .id("tasks.progress")
                        .test_support()
                        .aria_label(progress.clone())
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(progress),
                )
                .child(
                    div()
                        .w(ui::theme::room::PROGRESS_W)
                        .h(ui::theme::room::PROGRESS_H)
                        .rounded(ui::radius::PILL)
                        .bg(t.line)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded(ui::radius::PILL)
                                .bg(t.accent),
                        ),
                )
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
            .children(self.pending.iter().map(|row| {
                let retry = row.receipt.clone();
                let remove = row.receipt.clone();
                div()
                    .id(SharedString::from(format!("tasks.pending.{}", row.receipt)))
                    .test_support()
                    .flex()
                    .flex_col()
                    .gap(space::XS)
                    .text_size(text::small())
                    .child(row.title.clone())
                    .when(row.saving, |d| d.child("Saving task…"))
                    .when(!row.saving, |d| {
                        d.child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap(space::XS)
                                .child(
                                    div()
                                        .text_color(theme(cx).error)
                                        .child("Task could not be added"),
                                )
                                .child(
                                    ui::quiet_button(
                                        SharedString::from(format!("tasks.retry.{retry}")),
                                        "Retry",
                                        cx,
                                    )
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .tab_index(0)
                                    .on_hint_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.add(retry.clone(), cx)
                                        }),
                                    ),
                                )
                                .child(
                                    ui::quiet_button(
                                        SharedString::from(format!("tasks.dismiss.{remove}")),
                                        "Dismiss",
                                        cx,
                                    )
                                    .test_support()
                                    .role(gpui_kit::Role::Button)
                                    .tab_index(0)
                                    .on_hint_click(
                                        cx.listener(move |this, _, _, cx| {
                                            this.pending.retain(|row| row.receipt != remove);
                                            cx.notify();
                                        }),
                                    ),
                                ),
                        )
                    })
            }))
            .child(ui::input(&self.input, cx).id("tasks.add"))
    }
}
