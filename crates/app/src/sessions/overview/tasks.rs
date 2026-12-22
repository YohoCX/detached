use std::collections::HashMap;

use detached_core::sessions::tasks::{Edit, Item, Task};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{InputEvent, InputState};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    KeyDownEvent, ParentElement, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Task as Job, Window, div, prelude::FluentBuilder, relative,
};
use kernel::calls::Scope;
use kernel::resource::Interest;
use kernel::workset::tasks::{self, Tasks};
use kernel::workspace::Workspace;

use super::board::{self, RailWorker};
use super::{Overview, section_label};
use crate::chat;
use ui::key_hints::{HintChange, HintClick};
use ui::theme::{control, mono, room};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(super) struct TaskList {
    scope: Scope,
    session: String,
    tasks: Interest<Tasks>,
    input: Entity<InputState>,
    add_focus: FocusHandle,
    adding: bool,
    pending: Vec<PendingTask>,
    _input_sub: Subscription,
}

struct PendingTask {
    receipt: String,
    title: String,
    saving: bool,
}

impl TaskList {
    pub(super) fn new(window: &mut Window, cx: &mut Context<Overview>) -> Self {
        let w = Workspace::get(cx);
        let (scope, session) = (w.scope().clone(), w.session_id().to_owned());
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Add a task…"));
        let _input_sub = cx.subscribe_in(&input, window, |this, input, e: &InputEvent, w, cx| {
            let Some(named) = this.named.as_mut() else {
                return;
            };
            match e {
                InputEvent::PressEnter { .. } => {
                    let title = input.read(cx).value().trim().to_owned();
                    if title.is_empty() {
                        return;
                    }
                    input.update(cx, |i, cx| i.set_value("", w, cx));
                    let receipt = detached_core::backend::random();
                    named.tasks.pending.push(PendingTask {
                        receipt: receipt.clone(),
                        title,
                        saving: false,
                    });
                    named.tasks.add(receipt, cx);
                }
                InputEvent::Blur
                    if input.read(cx).value().trim().is_empty() && named.tasks.adding =>
                {
                    named.tasks.adding = false;
                    cx.notify();
                }
                _ => {}
            }
        });
        Self {
            tasks: Interest::view(tasks::get(cx, scope.clone()), cx),
            scope,
            session,
            input,
            add_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            adding: false,
            pending: Vec::new(),
            _input_sub,
        }
    }

    pub(super) fn list(&self, cx: &App) -> Vec<Task> {
        self.tasks
            .read(cx)
            .value
            .as_ref()
            .and_then(|all| all.get(&self.session))
            .map(|list| list.tasks.clone())
            .unwrap_or_default()
    }

    pub(super) fn start_adding(&mut self, window: &mut Window, cx: &mut Context<Overview>) {
        self.adding = true;
        self.input.update(cx, |i, cx| i.focus(window, cx));
        cx.notify();
    }

    pub(super) fn stop_adding(&mut self, window: &mut Window, cx: &mut Context<Overview>) {
        self.adding = false;
        self.input.update(cx, |i, cx| i.set_value("", window, cx));
        cx.notify();
    }

    pub(super) fn add(&mut self, receipt: String, cx: &mut Context<Overview>) {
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
        kernel::spawn_entity(cx, async move |this, cx| {
            let saved = saved.await;
            _ = this.update(cx, |this, cx| {
                if let Some(named) = this.named.as_mut() {
                    if saved {
                        named.tasks.pending.retain(|row| row.receipt != receipt);
                    } else if let Some(row) = named
                        .tasks
                        .pending
                        .iter_mut()
                        .find(|row| row.receipt == receipt)
                    {
                        row.saving = false;
                    }
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub(super) fn edit(
        &self,
        items: Vec<Item>,
        remove: Vec<u32>,
        cx: &mut Context<Overview>,
    ) -> Job<bool> {
        let edit = Edit {
            items,
            remove,
            ..Edit::default()
        };
        let done = tasks::edit(cx, self.scope.clone(), self.session.clone(), edit);
        kernel::spawn_or(
            cx,
            || false,
            async move |cx| match done.await {
                Ok(()) => true,
                Err(e) => {
                    cx.update(|cx| kernel::activity::say(e.to_string(), true, cx));
                    false
                }
            },
        )
    }

    pub(super) fn render(
        &self,
        list: &[Task],
        task_workers: &HashMap<u32, RailWorker>,
        cx: &Context<Overview>,
    ) -> AnyElement {
        let t = theme(cx);
        let progress = (!list.is_empty()).then(|| {
            let done = list.iter().filter(|t| t.done()).count();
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
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(progress),
                )
                .child(
                    div()
                        .w(room::PROGRESS_W)
                        .h(room::PROGRESS_H)
                        .rounded(radius::PILL)
                        .bg(t.line)
                        .overflow_hidden()
                        .child(
                            div()
                                .h_full()
                                .w(relative(ratio))
                                .rounded(radius::PILL)
                                .bg(t.accent),
                        ),
                )
        });

        let add_btn = ui::titled(
            ui::icon_button("tasks.addToggle", Icon::Plus.size(control::SMALL_ICON), cx)
                .h_auto()
                .min_w_0()
                .p(space::XXS)
                .rounded(radius::LETTER),
            "Add a task…",
        )
        .test_support()
        .track_focus(&self.add_focus)
        .opacity(0.)
        .group_hover(ui::HOVER, |s| s.opacity(1.))
        .focus_visible(|s| s.opacity(1.).shadow(vec![ui::marker(cx)]))
        .on_key_down(|e, _, cx| {
            // Board handles Enter/Space on key-down while the button waits for key-up.
            if !e.keystroke.modifiers.modified()
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
            }
        })
        .on_hint_click(cx.listener(|this, _, w, cx| {
            if let Some(named) = this.named.as_mut() {
                named.tasks.start_adding(w, cx);
            }
        }));

        let header = div()
            .id("tasks.header")
            .test_support()
            .group(ui::HOVER)
            .flex()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .child(section_label("tasks.label", "Tasks", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::XS)
                    .children(progress)
                    .child(add_btn),
            );

        let rows: Vec<_> = list
            .iter()
            .map(|task| self.row(task, task_workers.get(&task.id), cx))
            .collect();

        let pending_rows = self.pending.iter().map(|row| {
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
                                .role(Role::Button)
                                .tab_index(0)
                                .on_hint_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(named) = this.named.as_mut() {
                                            named.tasks.add(retry.clone(), cx);
                                        }
                                    },
                                )),
                            )
                            .child(
                                ui::quiet_button(
                                    SharedString::from(format!("tasks.dismiss.{remove}")),
                                    "Dismiss",
                                    cx,
                                )
                                .test_support()
                                .role(Role::Button)
                                .tab_index(0)
                                .on_hint_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Some(named) = this.named.as_mut() {
                                            named.tasks.pending.retain(|r| r.receipt != remove);
                                            cx.notify();
                                        }
                                    },
                                )),
                            ),
                    )
                })
        });

        let add_input = self.adding.then(|| {
            div()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if e.keystroke.key == "escape" {
                        if let Some(named) = this.named.as_mut() {
                            named.tasks.stop_adding(w, cx);
                        }
                        w.focus(&this.focus, cx);
                        cx.stop_propagation();
                    }
                }))
                .child(ui::input(&self.input, cx).id("tasks.add"))
        });

        div()
            .id("tasks")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(header)
            .children(rows)
            .children(pending_rows)
            .children(add_input)
            .into_any_element()
    }

    fn row(
        &self,
        task: &Task,
        worker: Option<&RailWorker>,
        cx: &Context<Overview>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let id = task.id;
        let by_el = task.by.as_deref().map(|by| {
            let shown = match by.strip_prefix("loop:") {
                Some(plan) => format!("loop {}", plan.chars().take(6).collect::<String>()),
                None => chat::name_of(by, cx),
            };
            let by_raw = by.to_owned();
            if let Some(worker) = worker {
                let tip = worker.tooltip.clone();
                let open = worker.open.clone();
                let status_color = match worker.signal {
                    Signal::Wait => t.wait,
                    Signal::Fail => t.fail,
                    _ => t.muted,
                };
                ui::pressable(SharedString::from(format!("tasks.by.{id}")))
                    .test_support()
                    .role(Role::Button)
                    .tab_index(0)
                    .aria_label(shown)
                    .aria_description(by_raw)
                    .flex_none()
                    .gap(space::XS)
                    .px(space::XS)
                    .py(space::XXS)
                    .rounded(radius::BADGE)
                    .hover(|s| s.bg(t.hover))
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .tooltip(move |w, cx| board::render_agent_tooltip(&tip, w, cx))
                    .on_hint_click(move |_, w, cx| open(w, cx))
                    .child(ui::signal_dot(worker.signal, cx))
                    .child(
                        div()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(status_color)
                            .child(worker.trailing.clone()),
                    )
                    .into_any_element()
            } else {
                div()
                    .id(SharedString::from(format!("tasks.by.{id}")))
                    .test_support()
                    .aria_label(shown.clone())
                    .aria_description(by_raw)
                    .flex_none()
                    .max_w(control::tag_max())
                    .truncate()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(shown)
                    .into_any_element()
            }
        });
        div()
            .id(SharedString::from(format!("tasks.row.{id}")))
            .test_support()
            .aria_label(task.title.clone())
            .group(ui::HOVER)
            .flex()
            .items_center()
            .gap(space::XS)
            .py(space::XXS)
            .child(
                Checkbox::new(SharedString::from(format!("tasks.check.{id}")))
                    .checked(task.done())
                    .on_hint_change(
                        true,
                        cx.listener(move |this, done: &bool, _, cx| {
                            if let Some(named) = this.named.as_ref() {
                                let tick = Item {
                                    id: Some(id),
                                    done: Some(*done),
                                    ..Item::default()
                                };
                                named.tasks.edit(vec![tick], vec![], cx).detach();
                            }
                        }),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_size(text::small())
                    .text_color(if task.done() { t.muted } else { t.fg })
                    .when(task.done(), |d| d.line_through())
                    .child(task.title.clone()),
            )
            .children(by_el)
            .child(
                ui::hover_button(
                    SharedString::from(format!("tasks.remove.{id}")),
                    Icon::Close.size(control::SMALL_ICON),
                    "Remove task",
                    cx,
                )
                .test_support()
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    if let Some(named) = this.named.as_ref() {
                        named.tasks.edit(vec![], vec![id], cx).detach();
                    }
                })),
            )
    }
}
