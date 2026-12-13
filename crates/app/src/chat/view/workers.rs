use detached_core::inbox::WorkerOutcome;
use gpui_kit::ElementId;
use kernel::session::plan_loop::{StepState, plans};

use super::*;
use crate::chat::{self, SessionChat};

pub(super) struct Panel {
    open: bool,
    completed: bool,
    report: Option<String>,
    trigger: FocusHandle,
    close: FocusHandle,
    watches: HashMap<EntityId, Subscription>,
}

impl Panel {
    pub(super) fn new(cx: &mut Context<ChatView>) -> Self {
        Self {
            open: false,
            completed: false,
            report: None,
            trigger: cx.focus_handle(),
            close: cx.focus_handle(),
            watches: HashMap::new(),
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.open
    }
}

#[derive(PartialEq, Eq, Clone, Copy)]
enum Group {
    Running,
    Paused,
    Completed,
}

impl Group {
    fn label(self) -> &'static str {
        match self {
            Self::Running => "In progress",
            Self::Paused => "Paused",
            Self::Completed => "Completed",
        }
    }
}

struct WorkerRow {
    title: String,
    group: Group,
    status: String,
    conversation: Option<SessionChat>,
    report: Option<String>,
}

fn outcome_label(outcome: WorkerOutcome) -> &'static str {
    match outcome {
        WorkerOutcome::Completed => "Succeeded",
        WorkerOutcome::Failed => "Failed",
        WorkerOutcome::Cancelled => "Cancelled",
    }
}

fn rows(chat: &Chat, cx: &App) -> BTreeMap<String, WorkerRow> {
    let scope = chat.scope();
    let workset = chat
        .owner()
        .map_or_else(|| Workspace::get(cx).session_id_in(scope), |(_, id)| id);
    let chats = chat::chats_of(scope, workset, cx);
    let reports = chat::worker_reports(scope, &chats, cx);
    let mut rows = BTreeMap::new();

    for chat in &chats {
        let id = chat.key(cx);
        let Some(worker) = &chat.worker else { continue };
        let worker = worker.read(cx);
        let (group, status) = if worker.is_waiting() {
            let reason = worker.items.iter().rev().find_map(|item| match item {
                Item::Ask {
                    tool,
                    answer: Answer::Waiting,
                    questions,
                    ..
                } => Some(
                    questions
                        .iter()
                        .map(|question| question.question.trim())
                        .find(|question| !question.is_empty())
                        .or_else(|| {
                            tool.title
                                .as_deref()
                                .map(str::trim)
                                .filter(|title| !title.is_empty())
                        })
                        .unwrap_or("Waiting for approval"),
                ),
                _ => None,
            });
            (
                Group::Paused,
                reason.unwrap_or("Waiting for approval").to_owned(),
            )
        } else if worker.state == State::Starting {
            (Group::Running, "Starting".into())
        } else if worker.busy() && worker.state != State::Running {
            let reason = worker
                .failure
                .as_ref()
                .map_or("Waiting to resume", |failure| &failure.text);
            (Group::Paused, reason.to_owned())
        } else if worker.busy() {
            (Group::Running, "Working".into())
        } else {
            (
                Group::Completed,
                outcome_label(worker.worker_outcome()).into(),
            )
        };
        rows.insert(
            id,
            WorkerRow {
                title: chat.title(cx),
                group,
                status,
                conversation: Some(chat.clone()),
                report: None,
            },
        );
    }

    for plan in plans(scope, cx).filter(|plan| plan.workset == workset) {
        let Some(id) = &plan.step.worker else {
            continue;
        };
        let (group, status) = match &plan.state {
            StepState::Paused(reason) => (Group::Paused, reason.as_str()),
            StepState::Sleeping(_) => (Group::Paused, "Waiting to retry"),
            StepState::Checking => (Group::Running, "Checking changes"),
            StepState::Stopping => (Group::Running, "Stopping"),
            StepState::Settled(_) => continue,
            _ if rows.contains_key(id) => continue,
            _ => (Group::Running, "Working"),
        };
        let row = rows.entry(id.clone()).or_insert_with(|| WorkerRow {
            title: plan.step.item.clone(),
            group,
            status: String::new(),
            conversation: None,
            report: None,
        });
        row.group = group;
        row.status = status.into();
    }

    for (id, report) in reports {
        let row = rows.entry(id.clone()).or_insert_with(|| {
            let conversation = chats.iter().find(|chat| chat.key(cx) == id).cloned();
            let title = conversation
                .as_ref()
                .map_or_else(|| format!("Worker {}", report.from), |chat| chat.title(cx));
            WorkerRow {
                title,
                group: Group::Completed,
                status: String::new(),
                conversation,
                report: None,
            }
        });
        if let Some(worker) = &report.worker {
            if !worker.brief.is_empty() {
                row.title = worker.brief.clone();
            }
            row.status = outcome_label(worker.outcome).into();
        } else if row.group != Group::Completed || row.status.is_empty() {
            row.status = "Report ready".into();
        }
        row.group = Group::Completed;
        row.report = Some(report.text.clone());
    }
    rows
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, cx: &App) -> Button {
    let label = label.into();
    let t = theme(cx);
    Button::new(id)
        .accessibility_label(label.clone())
        .h(ui::theme::control::height())
        .px(space::MD)
        .rounded(radius::ITEM)
        .text_size(text::small())
        .text_color(t.fg)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.bg(t.active_bg))
        .child(label)
}

impl ChatView {
    pub(super) fn close_workers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workers.open = false;
        self.workers.report = None;
        self.workers.watches.clear();
        self.workers.trigger.focus(window, cx);
        cx.notify();
    }

    pub(super) fn workers_header(&self, cx: &Context<Self>) -> Div {
        let t = theme(cx);
        div()
            .flex()
            .flex_none()
            .justify_end()
            .px(space::MD)
            .py(space::XS)
            .border_b_1()
            .border_color(t.line)
            .child(ui::key_hints::hint_button(
                button("chat.workers.open", "Workers", cx)
                    .track_focus(&self.workers.trigger)
                    .aria_expanded(self.workers.open),
                "Workers",
                true,
                cx.listener(|this, _, window, cx| {
                    if this.workers.open {
                        this.close_workers(window, cx);
                    } else {
                        this.workers.open = true;
                        this.workers.completed = false;
                        this.workers.close.focus(window, cx);
                        cx.notify();
                    }
                }),
            ))
    }

    pub(super) fn workers_panel(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.workers.open {
            return None;
        }
        let t = theme(cx);
        let rows = rows(self.session.read(cx), cx);
        let live: HashMap<_, _> = rows
            .values()
            .filter_map(|row| row.conversation.as_ref()?.worker.as_ref())
            .map(|worker| (worker.entity_id(), worker))
            .collect();
        self.workers.watches.retain(|id, _| live.contains_key(id));
        for (id, worker) in live {
            self.workers
                .watches
                .entry(id)
                .or_insert_with(|| cx.observe(worker, |_, _, cx| cx.notify()));
        }
        let header = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_between()
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .text_size(text::heading())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("Workers"),
            )
            .child(ui::key_hints::hint_button(
                button("chat.workers.close", "Close workers", cx).track_focus(&self.workers.close),
                "Close workers",
                true,
                cx.listener(|this, _, window, cx| this.close_workers(window, cx)),
            ));
        let contents = div()
            .id("chat.workers.content")
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .gap(space::MD)
            .p(space::MD);
        let contents = if let Some(row) = self.workers.report.as_ref().and_then(|id| rows.get(id))
            && let Some(report) = &row.report
        {
            contents
                .child(ui::key_hints::hint_button(
                    button("chat.workers.back", "Back to workers", cx),
                    "Back to workers",
                    true,
                    cx.listener(|this, _, window, cx| {
                        this.workers.report = None;
                        this.workers.close.focus(window, cx);
                        cx.notify();
                    }),
                ))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.title.clone()),
                )
                .child(div().text_color(t.muted).child(row.status.clone()))
                .child(report.clone())
        } else if rows.is_empty() {
            contents.child(
                div()
                    .text_color(t.muted)
                    .child("No workers in this session"),
            )
        } else {
            contents.children(
                [Group::Running, Group::Paused, Group::Completed].map(|group| {
                    let members = rows.iter().filter(|(_, row)| row.group == group);
                    let heading = format!("{} · {}", group.label(), members.clone().count());
                    let expanded = group != Group::Completed || self.workers.completed;
                    let section = div().flex().flex_col().gap(space::XS);
                    let section = if group == Group::Completed {
                        section.child(ui::key_hints::hint_button(
                            button("chat.workers.completed", heading.clone(), cx)
                                .aria_expanded(expanded),
                            &heading,
                            true,
                            cx.listener(|this, _, _, cx| {
                                this.workers.completed = !this.workers.completed;
                                cx.notify();
                            }),
                        ))
                    } else {
                        section.child(
                            div()
                                .text_size(text::small())
                                .text_color(t.muted)
                                .child(heading),
                        )
                    };
                    section.when(expanded, |section| {
                        section
                            .children(members.map(|(id, worker)| self.worker_row(id, worker, cx)))
                    })
                }),
            )
        };
        Some(
            div()
                .id("chat.workers")
                .test_support()
                .role(Role::Group)
                .aria_label("Session workers")
                .absolute()
                .right_0()
                .top_0()
                .bottom_0()
                .w_full()
                .max_w(theme::scale(px(350.)))
                .flex()
                .flex_col()
                .bg(t.panel_bg)
                .border_l_1()
                .border_color(t.line)
                .occlude()
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        cx.stop_propagation();
                        this.close_workers(window, cx);
                    }
                }))
                .child(header)
                .child(contents)
                .into_any_element(),
        )
    }

    fn worker_row(&self, id: &str, worker: &WorkerRow, cx: &Context<Self>) -> Div {
        let t = theme(cx);
        let conversation = worker.conversation.clone().map(|chat| {
            let label = format!("Open conversation for {}", worker.title);
            button(
                SharedString::from(format!("chat.workers.conversation.{id}")),
                "Open chat",
                cx,
            )
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.close_workers(window, cx);
                chat.open(cx);
            }))
        });
        let report = worker.report.as_ref().map(|_| {
            let label = format!("Read report for {}", worker.title);
            let id = id.to_owned();
            button(
                SharedString::from(format!("chat.workers.report.{id}")),
                "Read report",
                cx,
            )
            .accessibility_label(label)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.workers.report = Some(id.clone());
                this.workers.close.focus(window, cx);
                cx.notify();
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap(space::XS)
            .p(space::SM)
            .rounded(radius::ITEM)
            .bg(t.card)
            .child(div().text_size(text::body()).child(worker.title.clone()))
            .child(
                div()
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(worker.status.clone()),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::XS)
                    .children(conversation)
                    .children(report),
            )
    }
}
