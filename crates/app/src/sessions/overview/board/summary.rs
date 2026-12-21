use detached_core::inbox::WorkerOutcome;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, Context, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::inbox::Messages;
use kernel::session::{Answer, Item};
use kernel::workset::{MissionStage, MissionView};

use super::super::Overview;
use super::{
    QuickLookItem, Snapshot, format_elapsed, format_started_at, format_tokens_cost,
    open_quick_look, session_provider_model,
};
use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room as room_size};
use ui::{self, Signal, radius, space, text, theme};

pub(in super::super) fn mission_block(
    session_name: &str,
    mission: Option<&MissionView>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let (stage_label, stage_signal) = match mission.map(|m| &m.stage) {
        Some(MissionStage::Approved(rev)) => (format!("r{rev} ✓"), Signal::Ready),
        Some(MissionStage::Awaiting) => ("Awaiting approval".into(), Signal::Wait),
        _ => ("Draft".into(), Signal::Neutral),
    };
    let goal = mission
        .map(|m| m.goal.trim())
        .filter(|g| !g.is_empty())
        .map(str::to_owned);
    let goal_tip = goal.clone();
    ui::card(div(), cx)
        .id("room.mission")
        .test_support()
        .aria_label(format!("{session_name} · {stage_label}"))
        .flex()
        .flex_col()
        .gap(space::XXS)
        .px(space::MD)
        .py(space::SM)
        .child(
            div()
                .flex()
                .min_w_0()
                .items_center()
                .justify_between()
                .gap(space::SM)
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(session_name.to_owned()),
                )
                .child(
                    div()
                        .id("room.mission.stage")
                        .test_support()
                        .aria_label(stage_label.clone())
                        .flex()
                        .flex_none()
                        .items_center()
                        .gap(space::XS)
                        .px(space::SM)
                        .py(space::XXS)
                        .rounded(radius::PILL)
                        .bg(t.card_inset)
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(match stage_signal {
                            Signal::Ready => t.ready,
                            Signal::Wait => t.wait,
                            _ => t.muted,
                        })
                        .child(ui::signal_dot(stage_signal, cx))
                        .child(stage_label),
                ),
        )
        .when_some(goal, |d, goal| {
            let tip = goal_tip.unwrap_or_default();
            d.child(
                div()
                    .id("room.mission.goal")
                    .test_support()
                    .aria_label(goal.clone())
                    .min_w_0()
                    .line_clamp(2)
                    .text_ellipsis()
                    .text_size(text::label())
                    .text_color(t.muted)
                    .tooltip(ui::tooltip::for_text(tip))
                    .child(goal),
            )
        })
        .into_any_element()
}

pub(in super::super) fn conductor_summary(
    scope: &ScopeId,
    chats: &[chat::SessionChat],
    snap: &Snapshot,
    selected: Option<(usize, usize)>,
    watches_count: usize,
    inbox_count: usize,
    cx: &Context<Overview>,
) -> Option<AnyElement> {
    let t = theme(cx);
    let now = util::now();
    let messages = Messages::in_scope(scope, cx);
    let last_report = messages.and_then(|m| {
        chats
            .iter()
            .filter(|chat| snap.filter.as_deref().is_none_or(|cid| chat.key(cx) == cid))
            .filter_map(|chat| {
                let id = chat.key(cx);
                m.saved
                    .inboxes
                    .get(&id)?
                    .messages
                    .iter()
                    .rev()
                    .find(|msg| msg.report && msg.from != id)
                    .map(|msg| {
                        let at = m.saved.dispatches.get(&msg.from).and_then(|d| {
                            d.stop
                                .as_ref()
                                .map(|s| s.at)
                                .or_else(|| d.activity.as_ref().map(|a| a.at))
                                .or(d.started_at)
                        });
                        (msg.from.clone(), msg, at)
                    })
            })
            .max_by_key(|(_, _, at)| at.map(|t| if t >= 100_000_000_000 { t } else { t * 1000 }))
    });

    let conductor_cards: Vec<AnyElement> = snap
        .conductors
        .iter()
        .enumerate()
        .map(|(idx, chat)| {
            let key = chat.key(cx);
            let is_selected = selected == Some((0, idx));
            let is_filtered = snap.filter.as_deref() == Some(key.as_str());
            let (state_text, full_state, signal) = conductor_state(chat, now, cx);
            let title = chat.title(cx);
            let tip = conductor_tooltip_data(chat, &title, &full_state, cx);
            let open_chat = chat.clone();
            let filter_key = key.clone();
            let multi = snap.multi_conductor;
            let aria = format!("{title} · {state_text}");
            ui::card_button(("room.conductor", idx), cx)
                .test_support()
                .role(Role::Button)
                .aria_label(aria)
                .aria_selected(is_selected || is_filtered)
                .w_full()
                .min_w_0()
                .h(room_size::row())
                .gap(space::SM)
                .px(space::SM)
                .when(is_selected || is_filtered, |d| {
                    d.bg(t.selected).shadow(vec![ui::marker(cx)])
                })
                .tooltip(move |w, cx| render_agent_tooltip(&tip, w, cx))
                .on_hint_click(cx.listener(move |this, _, window, cx| {
                    if let Some(named) = this.named.as_mut() {
                        named.board.lane = 0;
                        named.board.index = idx;
                        named.board.selected = Some(filter_key.clone());
                        if multi {
                            if named.board.conductor_filter.as_deref() == Some(filter_key.as_str())
                            {
                                open_chat.open(cx);
                            } else {
                                named.board.conductor_filter = Some(filter_key.clone());
                                window.focus(&this.focus, cx);
                            }
                        } else {
                            open_chat.open(cx);
                        }
                        cx.notify();
                    }
                }))
                .child(div().flex_none().child(ui::signal_dot(signal, cx)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(title),
                )
                .child(
                    div()
                        .flex_none()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(match signal {
                            Signal::Wait => t.wait,
                            Signal::Fail => t.fail,
                            _ => t.muted,
                        })
                        .child(state_text),
                )
                .into_any_element()
        })
        .collect();

    let report_row = last_report.map(|(worker_id, msg, started)| {
        let brief = msg
            .worker
            .as_ref()
            .map(|w| w.brief.as_str())
            .filter(|b| !b.is_empty())
            .map(str::to_owned)
            .unwrap_or_else(|| chat::name_of(&worker_id, cx));
        let mark = match msg.worker.as_ref().map(|w| w.outcome) {
            Some(WorkerOutcome::Completed) => "✓",
            Some(WorkerOutcome::Failed) => "✗",
            Some(WorkerOutcome::Cancelled) => "–",
            None => "•",
        };
        let age = started.map(|at| {
            let secs = if at >= 100_000_000_000 { at / 1000 } else { at };
            util::ago(secs, now)
        });
        let summary = match &age {
            Some(age) => format!("Last report: {} {mark} {age}", util::clip(&brief, 36)),
            None => format!("Last report: {} {mark}", util::clip(&brief, 36)),
        };
        let body = msg.text.clone();
        let subtitle = match age {
            Some(age) => format!("Report · {age}"),
            None => "Report".into(),
        };
        ui::pressable("room.conductor.lastReport")
            .test_support()
            .role(Role::Button)
            .aria_label(summary.clone())
            .w_full()
            .min_w_0()
            .px(space::SM)
            .py(space::XXS)
            .rounded(radius::ITEM)
            .text_size(text::label())
            .text_color(t.muted)
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .on_hint_click(move |_, w, cx| {
                open_quick_look(
                    vec![QuickLookItem::Note {
                        title: brief.clone(),
                        subtitle: subtitle.clone(),
                        body: body.clone(),
                        open: None,
                    }],
                    0,
                    None,
                    w,
                    cx,
                );
            })
            .child(div().min_w_0().truncate().child(summary))
    });

    let show_counts = watches_count > 0 || inbox_count > 0;
    if conductor_cards.is_empty() && report_row.is_none() && !show_counts {
        return None;
    }

    let counts_row = show_counts.then(|| {
        let counts_text = format!("Watches {watches_count} · Inbox {inbox_count}");
        div()
            .id("room.conductor.counts")
            .test_support()
            .aria_label(counts_text.clone())
            .px(space::SM)
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(counts_text)
    });

    Some(
        div()
            .id("room.conductor.state")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XS)
            .children(conductor_cards)
            .children(report_row)
            .children(counts_row)
            .into_any_element(),
    )
}

fn conductor_state(chat: &chat::SessionChat, now: i64, cx: &App) -> (String, String, Signal) {
    match chat.state(cx) {
        chat::State::Working => {
            let elapsed = chat
                .tab
                .chat
                .as_ref()
                .and_then(|c| c.read(cx).current())
                .and_then(|s| s.read(cx).turn_began_ms())
                .map(|ms| format_elapsed(now, ms));
            let label = match elapsed {
                Some(dur) => format!("Working {dur}"),
                None => "Working".into(),
            };
            (label.clone(), label, Signal::Pulse)
        }
        chat::State::Waiting => {
            let ask = chat
                .tab
                .chat
                .as_ref()
                .and_then(|c| c.read(cx).current())
                .and_then(|s| {
                    let s = s.read(cx);
                    s.items.iter().rev().find_map(|item| match item {
                        Item::Ask {
                            tool,
                            questions,
                            answer: Answer::Waiting,
                            ..
                        } => questions
                            .iter()
                            .map(|q| q.question.trim())
                            .find(|q| !q.is_empty())
                            .map(str::to_owned)
                            .or_else(|| chat::tool_title_in(tool, Some(&s.spec.repo), Some(48))),
                        _ => None,
                    })
                });
            let full = match ask {
                Some(q) => format!("Waiting · {}", util::clip(&q, 64)),
                None => "Waiting for you".into(),
            };
            ("Waiting".into(), full, Signal::Wait)
        }
        chat::State::Failed => ("Failed".into(), "Failed".into(), Signal::Fail),
        chat::State::Stopped => ("Stopped".into(), "Stopped".into(), Signal::Neutral),
        chat::State::Idle | chat::State::Done => ("Idle".into(), "Idle".into(), Signal::Neutral),
    }
}

#[derive(Clone)]
pub(in super::super) struct AgentTooltip {
    pub(in super::super) title: String,
    pub(in super::super) provider_model: Option<String>,
    pub(in super::super) repo_branch: Option<String>,
    pub(in super::super) resources: Option<String>,
    pub(in super::super) tokens_cost: Option<String>,
    pub(in super::super) started_at: Option<String>,
    pub(in super::super) detail: Option<String>,
}

pub(in super::super) fn render_agent_tooltip(
    tip: &AgentTooltip,
    w: &mut Window,
    cx: &mut App,
) -> gpui_kit::AnyView {
    let tip = tip.clone();
    ui::tooltip::element(w, cx, move |_, cx| {
        let t = theme(cx);
        let line = |text: String, is_mono: bool| {
            let d = div()
                .text_size(text::label())
                .text_color(t.muted)
                .child(text.clone().test_text(text));
            if is_mono { d.font_family(mono(cx)) } else { d }
        };
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.fg)
                    .child(tip.title.clone().test_text(tip.title.clone())),
            )
            .when_some(tip.provider_model.clone(), |d, pm| d.child(line(pm, false)))
            .when_some(tip.repo_branch.clone(), |d, rb| d.child(line(rb, true)))
            .when_some(tip.resources.clone(), |d, res| {
                d.child(
                    div()
                        .id("room.agent.resources")
                        .test_support()
                        .aria_label(res.clone())
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(res.clone().test_text(res)),
                )
            })
            .when_some(tip.tokens_cost.clone(), |d, tc| d.child(line(tc, true)))
            .when_some(tip.started_at.clone(), |d, st| d.child(line(st, false)))
            .when_some(tip.detail.clone(), |d, det| d.child(line(det, false)))
    })
}

fn conductor_tooltip_data(
    chat: &chat::SessionChat,
    title: &str,
    full_state: &str,
    cx: &App,
) -> AgentTooltip {
    let live = chat.tab.chat.as_ref().map(|c| c.read(cx));
    let session = live.and_then(|c| c.current()).map(|s| s.read(cx));
    let provider_model = session
        .map(session_provider_model)
        .or_else(|| {
            live.map(|c| {
                match c
                    .model
                    .as_deref()
                    .filter(|m| !m.is_empty() && *m != "default")
                {
                    Some(m) => format!("{} · {m}", c.provider.name),
                    None => c.provider.name.to_owned(),
                }
            })
        })
        .or_else(|| chat.past.as_ref().map(|(p, ..)| p.name.to_owned()));
    let resources = session
        .and_then(|s| s.resources(cx))
        .map(|u| util::format_usage(&u));
    let tokens_cost = session.and_then(|s| format_tokens_cost(s.tokens, s.cost));
    let started_at = session
        .and_then(|s| s.turn_began_ms())
        .map(format_started_at);
    let detail =
        (full_state != "Idle" && !full_state.starts_with("Working")).then(|| full_state.to_owned());
    AgentTooltip {
        title: title.to_owned(),
        provider_model,
        repo_branch: None,
        resources,
        tokens_cost,
        started_at,
        detail,
    }
}
