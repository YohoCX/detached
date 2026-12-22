use std::collections::HashMap;
use std::rc::Rc;

use detached_core::inbox::WorkerOutcome;
use detached_core::sessions::tasks::Task as SessionTask;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Role, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::council::live as council;
use kernel::inbox::Messages;
use kernel::session::plan_loop;

use super::super::{Overview, section_label};
use super::actions::{card_quick_look, open_card};
use super::summary::{AgentTooltip, render_agent_tooltip};
use super::{
    Snapshot, card_session, format_elapsed, format_started_at, format_tokens_cost,
    session_provider_model,
};
use crate::chat::board::{Card, CardKind, Lane};
use crate::util;
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Signal, radius, space, text, theme, tree};

type WorkerOpen = Rc<dyn Fn(&mut Window, &mut App)>;

pub(in super::super) struct RailWorker {
    pub(in super::super) key: String,
    pub(in super::super) name: String,
    pub(in super::super) signal: Signal,
    pub(in super::super) trailing: String,
    pub(in super::super) folded: bool,
    pub(in super::super) tooltip: AgentTooltip,
    pub(in super::super) open: WorkerOpen,
}

pub(in super::super) fn partition_rail_workers(
    scope: &ScopeId,
    snap: &Snapshot,
    tasks: &[SessionTask],
    cx: &App,
) -> (HashMap<u32, RailWorker>, Vec<RailWorker>) {
    let now = util::now();
    let messages = Messages::in_scope(scope, cx);
    let plans: Vec<_> = plan_loop::plans(scope, cx).collect();
    let mut by_task: HashMap<u32, RailWorker> = HashMap::new();
    let mut unmatched: Vec<RailWorker> = Vec::new();

    for card in &snap.rail_cards {
        let matched_task = match_task_for_card(card, &plans, tasks);
        let name = matched_task
            .map(|t| t.title.clone())
            .unwrap_or_else(|| worker_task_name(card, messages, &plans, cx));
        let worker = build_rail_worker(scope, card, name, now, cx);
        if let Some(task) = matched_task {
            let replace = by_task
                .get(&task.id)
                .is_none_or(|prev| prev.folded && !worker.folded);
            if replace {
                by_task.insert(task.id, worker);
            }
        } else {
            unmatched.push(worker);
        }
    }

    (by_task, unmatched)
}

fn match_task_for_card<'a>(
    card: &Card,
    plans: &[&plan_loop::StepView],
    tasks: &'a [SessionTask],
) -> Option<&'a SessionTask> {
    let matching = || {
        tasks
            .iter()
            .filter(|t| t.by.as_deref() == Some(card.key.as_str()))
    };
    if let Some(task) = matching().find(|t| !t.done()).or_else(|| matching().next()) {
        return Some(task);
    }
    if let CardKind::Loop { step, .. } = card.kind
        && let Some(plan) = plans
            .iter()
            .find(|p| p.step.worker.as_deref() == Some(card.key.as_str()))
    {
        let by_key = format!("loop:{}", plan.step.plan);
        let loop_tasks: Vec<_> = tasks
            .iter()
            .filter(|t| t.by.as_deref() == Some(by_key.as_str()))
            .collect();
        return loop_tasks
            .iter()
            .copied()
            .find(|t| !t.done() && t.title == plan.step.item)
            .or_else(|| {
                loop_tasks
                    .iter()
                    .copied()
                    .find(|t| t.title == plan.step.item)
            })
            .or_else(|| step.checked_sub(1).and_then(|i| loop_tasks.get(i).copied()));
    }
    None
}

fn worker_task_name(
    card: &Card,
    messages: Option<&kernel::inbox::View>,
    plans: &[&plan_loop::StepView],
    cx: &App,
) -> String {
    let first = |s: &str| {
        s.lines()
            .map(str::trim)
            .find(|l| !l.is_empty())
            .map(str::to_owned)
    };
    if let Some(dispatch) = messages.and_then(|m| m.saved.dispatches.get(&card.key))
        && let Some(line) = first(&dispatch.brief)
    {
        return line;
    }
    if let Some(plan) = plans
        .iter()
        .find(|p| p.step.worker.as_deref() == Some(card.key.as_str()))
        && let Some(line) = first(&plan.step.item)
    {
        return util::short_text_paths(&line, Some(&plan.repo), None);
    }
    if let Some(chat) = &card.conversation
        && let Some(line) = first(chat.topic(cx))
    {
        return line;
    }
    if let Some(line) = first(&card.title) {
        return line;
    }
    card.repo
        .as_deref()
        .and_then(|r| r.split(" · ").next())
        .map(str::to_owned)
        .unwrap_or_else(|| "Worker".into())
}

fn build_rail_worker(scope: &ScopeId, card: &Card, name: String, now: i64, cx: &App) -> RailWorker {
    let (signal, trailing, folded) = match card.lane {
        Lane::Working => {
            let dur = card
                .started
                .map(|ms| format_elapsed(now, ms))
                .unwrap_or_else(|| "working".into());
            (Signal::Pulse, dur, false)
        }
        Lane::NeedsYou => (Signal::Wait, "waiting".into(), false),
        Lane::Done => match card.outcome {
            Some(WorkerOutcome::Failed) => (Signal::Fail, "failed".into(), false),
            Some(WorkerOutcome::Cancelled) => (Signal::Neutral, "cancelled".into(), true),
            Some(WorkerOutcome::Completed) | None => (Signal::Ready, "done".into(), true),
        },
        Lane::Planned => (Signal::Neutral, "planned".into(), true),
    };

    let session_entity = card_session(card, cx);
    let session = session_entity.as_ref().map(|s| s.read(cx));

    let (provider_model, resources, cost) = match &card.kind {
        CardKind::Council {
            repo,
            task,
            run,
            active,
            total,
        } => {
            let live = council::all_in(scope, cx).into_iter().find(|r| {
                let r = r.read(cx);
                r.repo == *repo && r.task == *task && r.run == *run
            });
            let pm = Some(format!("Council · {active}/{total} seats"));
            let res = live.and_then(|r| council_resources(r.read(cx), cx));
            (pm, res, None)
        }
        _ => {
            let pm = session.map(session_provider_model);
            let res = session
                .and_then(|s| s.resources(cx))
                .map(|u| util::format_usage(&u));
            let cost = session.and_then(|s| s.cost);
            (pm, res, cost)
        }
    };

    let tokens = session
        .map(|s| s.tokens.max(card.tokens))
        .unwrap_or(card.tokens);
    let tokens_cost = format_tokens_cost(tokens, cost);
    let started_at = card.started.map(format_started_at);
    let detail = match card.lane {
        Lane::NeedsYou => card.ask.clone().or_else(|| Some(card.status.clone())),
        Lane::Done if card.outcome == Some(WorkerOutcome::Failed) => {
            (!card.status.is_empty() && card.status != "Failed").then(|| card.status.clone())
        }
        _ => None,
    };

    let tooltip = AgentTooltip {
        title: name.clone(),
        provider_model,
        repo_branch: card.repo.clone(),
        resources,
        tokens_cost,
        started_at,
        detail,
    };

    let click_chat = card.conversation.clone();
    let click_kind = card.kind.clone();
    let click_ql = card.report.is_some().then(|| card_quick_look(card, cx));
    let open: WorkerOpen = Rc::new(move |window, cx| {
        open_card(
            click_chat.as_ref(),
            &click_kind,
            click_ql.as_ref(),
            window,
            cx,
        );
    });

    RailWorker {
        key: card.key.clone(),
        name,
        signal,
        trailing,
        folded,
        tooltip,
        open,
    }
}

fn council_resources(run: &council::Council, cx: &App) -> Option<String> {
    let mut mem = 0u64;
    let mut cpu = 0u32;
    let mut has_cpu = false;
    let mut any = false;
    let mut partial = false;
    let mut shared = false;
    for seat in &run.live {
        if let Some((_, Some(u))) = seat.activity(cx) {
            any = true;
            mem = mem.saturating_add(u.process.memory_bytes);
            if let Some(c) = u.process.cpu_percent {
                cpu = cpu.saturating_add(c);
                has_cpu = true;
            }
            partial |= u.process.partial;
            shared |= u.shared;
        }
    }
    if !any {
        return None;
    }
    let usage = kernel::session::resources::Usage {
        process: detached_core::os::ProcessUsage {
            memory_bytes: mem,
            cpu_percent: has_cpu.then_some(cpu),
            partial,
        },
        shared,
    };
    Some(util::format_usage(&usage))
}

pub(in super::super) fn workers_section(
    workers: &[RailWorker],
    extra_running: Vec<AnyElement>,
    done_open: bool,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    let active: Vec<&RailWorker> = workers.iter().filter(|w| !w.folded).collect();
    let done: Vec<&RailWorker> = workers.iter().filter(|w| w.folded).collect();
    if active.is_empty() && done.is_empty() && extra_running.is_empty() {
        return None;
    }
    let t = theme(cx);
    let done_block = (!done.is_empty()).then(|| {
        let label = format!("{} done", done.len());
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(
                ui::pressable("room.workers.done")
                    .test_support()
                    .role(Role::Button)
                    .tab_index(0)
                    .aria_label(label.clone())
                    .aria_expanded(done_open)
                    .w_full()
                    .min_w_0()
                    .gap(space::XS)
                    .px(space::XS)
                    .py(space::XXS)
                    .rounded(radius::ITEM)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(named) = this.named.as_mut() {
                            named.rail_done_open = !named.rail_done_open;
                            cx.notify();
                        }
                    }))
                    .child(tree::chevron(done_open))
                    .child(label),
            )
            .when(done_open, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XXS)
                        .pl(space::SM)
                        .children(done.iter().map(|w| worker_row(w, cx))),
                )
            })
    });

    Some(
        div()
            .id("room.workers")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(section_label("overview.running", "Workers", cx))
            .children(active.iter().map(|w| worker_row(w, cx)))
            .children(extra_running)
            .children(done_block)
            .into_any_element(),
    )
}

fn worker_row(worker: &RailWorker, cx: &App) -> AnyElement {
    let t = theme(cx);
    let tip = worker.tooltip.clone();
    let open = worker.open.clone();
    let status_color = match worker.signal {
        Signal::Wait => t.wait,
        Signal::Fail => t.fail,
        _ => t.muted,
    };
    ui::pressable(SharedString::from(format!("room.worker.{}", worker.key)))
        .test_support()
        .role(Role::Button)
        .tab_index(0)
        .aria_label(format!("{} · {}", worker.name, worker.trailing))
        .w_full()
        .min_w_0()
        .h(room_size::row())
        .gap(space::SM)
        .px(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .tooltip(move |w, cx| render_agent_tooltip(&tip, w, cx))
        .on_hint_click(move |_, w, cx| open(w, cx))
        .child(div().flex_none().child(ui::signal_dot(worker.signal, cx)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::small())
                .text_color(if worker.folded { t.muted } else { t.fg })
                .child(worker.name.clone()),
        )
        .child(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(status_color)
                .child(worker.trailing.clone()),
        )
        .into_any_element()
}
