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
        .flex_none()
        .whitespace_nowrap()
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
            .min_w_0()
            .items_center()
            .justify_between()
            .gap(space::SM)
            .px(space::MD)
            .py(space::SM)
            .border_b_1()
            .border_color(t.line)
            .child(
                div()
                    .min_w_0()
                    .truncate()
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
                        .flex_none()
                        .min_w_0()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.title.clone()),
                )
                .child(
                    div()
                        .flex_none()
                        .min_w_0()
                        .text_color(t.muted)
                        .child(row.status.clone()),
                )
                .child(div().flex_none().min_w_0().child(report.clone()))
        } else if rows.is_empty() {
            contents.child(
                div()
                    .flex_none()
                    .min_w_0()
                    .text_color(t.muted)
                    .child("No workers in this session"),
            )
        } else {
            contents.children(
                [Group::Running, Group::Paused, Group::Completed].map(|group| {
                    let members = rows.iter().filter(|(_, row)| row.group == group);
                    let heading = format!("{} · {}", group.label(), members.clone().count());
                    let expanded = group != Group::Completed || self.workers.completed;
                    let section = div().flex().flex_col().flex_none().min_w_0().gap(space::XS);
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

    fn worker_row(&self, id: &str, worker: &WorkerRow, cx: &Context<Self>) -> AnyElement {
        let conversation = worker.conversation.clone().map(|chat| {
            let label = format!("Open conversation for {}", worker.title);
            ui::key_hints::hint_button(
                button(
                    SharedString::from(format!("chat.workers.conversation.{id}")),
                    "Open chat",
                    cx,
                )
                .accessibility_label(label.clone()),
                &label,
                true,
                cx.listener(move |this, _, window, cx| {
                    this.close_workers(window, cx);
                    chat.open(cx);
                }),
            )
        });
        let report = worker.report.as_ref().map(|_| {
            let label = format!("Read report for {}", worker.title);
            let id = id.to_owned();
            ui::key_hints::hint_button(
                button(
                    SharedString::from(format!("chat.workers.report.{id}")),
                    "Read report",
                    cx,
                )
                .accessibility_label(label.clone()),
                &label,
                true,
                cx.listener(move |this, _, window, cx| {
                    this.workers.report = Some(id.clone());
                    this.workers.close.focus(window, cx);
                    cx.notify();
                }),
            )
        });
        worker_card(id, &worker.title, &worker.status, conversation, report, cx)
    }
}

fn worker_card(
    id: &str,
    title: &str,
    status: &str,
    conversation: Option<Button>,
    report: Option<Button>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let has_actions = conversation.is_some() || report.is_some();
    let title_tip = title.to_owned();
    let status_tip = status.to_owned();
    div()
        .id(SharedString::from(format!("chat.workers.row.{id}")))
        .test_support()
        .flex()
        .flex_col()
        .flex_none()
        .min_w_0()
        .gap(space::XS)
        .p(space::SM)
        .rounded(radius::ITEM)
        .bg(t.card)
        .child(
            div()
                .id(SharedString::from(format!("chat.workers.title.{id}")))
                .test_support()
                .w_full()
                .min_w_0()
                .text_size(text::body())
                .line_clamp(2)
                .text_ellipsis()
                .tooltip(move |window, cx| Tooltip::new(title_tip.clone()).build(window, cx))
                .child(title.to_owned()),
        )
        .child(
            div()
                .id(SharedString::from(format!("chat.workers.status.{id}")))
                .test_support()
                .w_full()
                .min_w_0()
                .text_size(text::small())
                .text_color(t.muted)
                .line_clamp(2)
                .text_ellipsis()
                .tooltip(move |window, cx| Tooltip::new(status_tip.clone()).build(window, cx))
                .child(status.to_owned()),
        )
        .when(has_actions, |d| {
            d.child(
                div()
                    .id(SharedString::from(format!("chat.workers.actions.{id}")))
                    .test_support()
                    .flex()
                    .flex_wrap()
                    .gap(space::XS)
                    .children(conversation)
                    .children(report),
            )
        })
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui_kit::test::TestWindowExt;
    use gpui_kit::{TestAppContext, VisualTestContext, WindowBounds, WindowOptions, size};

    struct CardHarness {
        with_action: bool,
    }

    impl Render for CardHarness {
        fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
            let long_title = "Long worker title that would wrap onto many lines inside a narrow drawer if not clamped cleanly to two lines";
            let long_status = "Waiting for approval on a multi-line tool request or failure reason that should clamp to two lines inside a narrow workers drawer";
            let action = self
                .with_action
                .then(|| button("chat.workers.report.w1", "Read report", cx));
            div().w(px(260.)).flex().flex_col().child(worker_card(
                "w1",
                long_title,
                long_status,
                None,
                action,
                cx,
            ))
        }
    }

    #[gpui_kit::test]
    fn worker_card_clamps_status_and_omits_empty_actions_row(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let options = cx.update(|cx| WindowOptions {
            window_bounds: Some(WindowBounds::centered(size(px(360.), px(400.)), cx)),
            ..WindowOptions::default()
        });
        let (window, view) = cx
            .update(|cx| {
                gpui_kit::open_window(options, cx, |_, cx| {
                    cx.new(|_| CardHarness { with_action: false })
                })
            })
            .unwrap();
        let vcx = &mut VisualTestContext::from_window(window, cx);
        vcx.update(|w, cx| w.render_frame(cx));

        assert!(
            vcx.update(|w, _| w.try_find("chat.workers.actions.w1").is_none()),
            "empty actions row is omitted when conversation and report are both None"
        );
        let title = vcx.update(|w, _| w.find("chat.workers.title.w1").bounds());
        let status = vcx.update(|w, _| w.find("chat.workers.status.w1").bounds());
        assert!(
            title.size.height <= ui::theme::scale(px(52.)),
            "worker title clamps to 2 lines: {title:?}"
        );
        assert!(
            status.size.height <= ui::theme::scale(px(44.)),
            "worker status clamps to 2 lines: {status:?}"
        );

        vcx.update(|w, cx| {
            view.update(cx, |v, cx| {
                v.with_action = true;
                cx.notify();
            });
            w.render_frame(cx);
        });
        assert!(
            vcx.update(|w, _| w.try_find("chat.workers.actions.w1").is_some()),
            "actions row renders when an action is present"
        );
    }
}
