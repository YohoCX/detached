mod sections;

use std::collections::HashMap;

use detached_core::backend::Question;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::session::{Answer, Item};
use kernel::waiting::{Entry, Kind};
use kernel::workspace::Workspace;

use super::data::{self, MissionCard};
use super::rails::section_label;
use crate::{chat, sessions, util, waiting};
use ui::key_hints::HintClick;
use ui::theme::{mono, segment};
use ui::{self, Signal, space, text, theme};

#[derive(Default)]
pub(super) struct OverviewState {
    picked: HashMap<String, String>,
    pub machine_filter: Option<Machine>,
    needs_focus: Option<FocusHandle>,
    pub focused_card: Option<String>,
    pub anchored_event: Option<String>,
    pub show_all_events: bool,
}

pub(super) fn render(
    waiting: &[Entry],
    attention: &[sessions::attention::MissionAttention],
    (ready, working): (&[MissionCard], &[MissionCard]),
    live_turns_count: usize,
    two_col: bool,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let head = sections::header(
        waiting.len() + attention.len(),
        ready.len(),
        live_turns_count,
        cx,
    );
    let needs_section = sections::needs_section(waiting, attention, state, cx);
    let focused_card = state.read(cx).focused_card.clone();
    let ready_section = sections::ready_section(ready, two_col, focused_card.as_deref(), cx);
    let working_section = sections::working_section(working, two_col, focused_card.as_deref(), cx);
    let completed = completed_missions(cx);
    let empty_missions = (waiting.is_empty()
        && attention.is_empty()
        && ready.is_empty()
        && working.is_empty()
        && completed.is_none()
        && live_turns_count == 0
        && crate::remote::active_host(cx)
            .is_none_or(|host| host.state == kernel::remote::LinkState::Online))
    .then(|| sections::empty_missions_card(cx));

    div()
        .id("overview.page")
        .test_support()
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .child(
            div()
                .id("overview.scroll")
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(space::XXL)
                .py(space::XL)
                .gap(space::XL)
                .child(head)
                .children(needs_section)
                .children(completed)
                .children(ready_section)
                .children(working_section)
                .children(empty_missions),
        )
        .into_any_element()
}

fn completed_missions(cx: &App) -> Option<AnyElement> {
    let w = Workspace::get(cx);
    let mut latest = std::collections::BTreeMap::new();
    for (_, _, entity) in chat::open(cx) {
        let chat = entity.read(cx);
        let Some((_, id)) = chat.owner() else {
            continue;
        };
        if chat.state(cx) != chat::State::Done {
            continue;
        }
        let Some(run) = chat.current().and_then(|s| s.read(cx).last_run()) else {
            continue;
        };
        let at = run.finished_at_ms;
        let key = w.scope().id().ui_key("sidebar.reviewed", &[id]);
        if kernel::ui_state::get::<i64>(&key, cx).is_some_and(|seen| seen >= at) {
            continue;
        }
        let row = latest
            .entry(id.to_owned())
            .or_insert((at, key, entity.clone()));
        if at > row.0 {
            row.0 = at;
            row.2 = entity;
        }
    }
    if latest.is_empty() {
        return None;
    }
    let mut latest: Vec<_> = latest.into_iter().collect();
    latest.sort_by_key(|(_, (at, ..))| std::cmp::Reverse(*at));
    Some(
        div()
            .id("overview.completed")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(section_label("While you were away", cx))
            .children(
                latest
                    .into_iter()
                    .enumerate()
                    .map(|(i, (id, (at, key, entity)))| {
                        let c = entity.read(cx);
                        let title = data::chat_session(c, cx);
                        let detail = c
                            .feed(cx)
                            .rev()
                            .find_map(|(_, item)| match item {
                                Item::Text(text) => Some(util::clip(text, 240)),
                                _ => None,
                            })
                            .unwrap_or_else(|| {
                                c.topic(cx)
                                    .map_or_else(|| "Turn finished".into(), util::first_line)
                            });
                        let dismiss = key.clone();
                        ui::card(div(), cx)
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .p(space::MD)
                            .overflow_hidden()
                            .child(
                                ui::pressable(("overview.completed.open", i))
                                    .test_support()
                                    .aria_label(title.clone())
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .flex_col()
                                    .items_stretch()
                                    .child(div().w_full().min_w_0().truncate().child(title))
                                    .child(
                                        div()
                                            .w_full()
                                            .min_w_0()
                                            .truncate()
                                            .text_size(text::small())
                                            .child(detail),
                                    )
                                    .on_hint_click(move |_, _, cx| {
                                        kernel::ui_state::set(&key, at, cx);
                                        chat::show_chat(&entity, cx);
                                    }),
                            )
                            .child(
                                ui::quiet_button(
                                    SharedString::from(format!("overview.completed.dismiss.{id}")),
                                    "Dismiss",
                                    cx,
                                )
                                .test_support()
                                .on_hint_click(move |_, w, cx| {
                                    kernel::ui_state::set(&dismiss, at, cx);
                                    w.refresh();
                                }),
                            )
                    }),
            )
            .into_any_element(),
    )
}

fn waiting_card(
    i: usize,
    entry: &Entry,
    show_machine: bool,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let key = waiting::key(entry);
    let (label, full_detail, signal) = waiting::label(entry, cx);
    let detail = if show_machine {
        waiting::detail(entry, cx)
    } else {
        full_detail.clone()
    };
    let pill = show_machine.then(|| waiting::machine_pill(("needs.machine", i), entry, cx));
    let online = entry
        .scope
        .as_ref()
        .is_none_or(|scope| chat::route(scope, cx).is_some_and(|route| route.is_connected()));
    let (ask, always) = if let Kind::Ask { id, session, .. } = &entry.kind
        && let Some(session) = session.upgrade()
    {
        let run = session.read(cx);
        let ask = data::ask_item(run, id);
        let always = ask.is_some_and(|(_, rule, _)| rule.or_else(|| run.ask_rule(id)).is_some());
        (ask, always)
    } else {
        (None, false)
    };
    let blocked = ask.is_some_and(|(tool, _, _)| data::council_blocked(tool));
    let choice = match (&entry.kind, ask) {
        (Kind::Ask { id, .. }, Some((_, _, questions))) => {
            data::single_choice(questions).map(|q| (id, q))
        }
        _ => None,
    };
    let picked = choice.and_then(|(id, _)| state.read(cx).picked.get(id));
    let options = choice.map(|(id, question)| {
        let (id, state) = (id.clone(), state.clone());
        question_choices(
            question,
            picked.map(String::as_str),
            "needs.opt",
            move |label, cx| {
                state.update(cx, |st, cx| {
                    st.picked.insert(id.clone(), label);
                    cx.notify();
                });
            },
            cx,
        )
    });
    let preview = match &entry.kind {
        Kind::Ask {
            question: false, ..
        } => ask.map(|(tool, _, _)| chat::tool_summary_in(tool, Some(&entry.repo), Some(72))),
        Kind::Ask { question: true, .. } => ask
            .and_then(|(_, _, questions)| questions.first())
            .filter(|_| choice.is_none())
            .map(|q| q.question.clone()),
        Kind::Fix { review, .. } => Some(review.branch.clone()),
    };
    let open = entry.clone();
    ui::card_button(SharedString::from(key.clone()), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(format!("{label} · {full_detail}"))
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .items_start()
        .gap(space::LG)
        .px(space::LG)
        .py(space::MD)
        .on_hint_click(move |_, w, cx| super::popups::ask_sheet::open(Some(key.clone()), w, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(card_head(label, pill, detail, signal, cx))
                .when_some(preview, |d, text| {
                    d.child(
                        div()
                            .id(("needs.preview", i))
                            .test_support()
                            .aria_label(SharedString::from(text.clone()))
                            .w_full()
                            .min_w_0()
                            .overflow_hidden()
                            .line_clamp(2)
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child(text),
                    )
                })
                .children(options),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .children(match &entry.kind {
                    Kind::Ask {
                        question: false, ..
                    } => [
                        ("needs.deny", "Deny", Answer::Rejected),
                        ("needs.always", "Always allow", Answer::Always),
                        ("needs.allow", "Allow once", Answer::Once),
                    ]
                    .into_iter()
                    .filter(|(_, _, answer)| match answer {
                        Answer::Always => always && online,
                        Answer::Once => !blocked,
                        _ => true,
                    })
                    .map(|(id, label, answer)| {
                        let entry = entry.clone();
                        let button = if answer == Answer::Once {
                            ui::primary_button((id, i), label, cx)
                        } else {
                            ui::quiet_button((id, i), label, cx)
                        };
                        let button = button
                            .aria_label(label)
                            .h(segment::height())
                            .when(online, |b| {
                                b.on_hint_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    data::answer(&entry, answer, cx);
                                })
                            })
                            .when(!online, |b| b.opacity(0.5).cursor_default());
                        ui::disabled(button, !online)
                            .test_support()
                            .into_any_element()
                    })
                    .collect::<Vec<_>>(),
                    Kind::Ask {
                        id, question: true, ..
                    } => {
                        let mut buttons = vec![open_button(
                            ("needs.openChat", i),
                            "Open question",
                            open,
                            cx,
                        )];
                        if choice.is_some() {
                            let active = online.then_some(picked).flatten();
                            let button = ui::primary_button(("needs.answer", i), "Send answer", cx)
                                .h(segment::height())
                                .when_some(active.cloned(), |b, picked| {
                                    let (entry, id, state) =
                                        (entry.clone(), id.clone(), state.clone());
                                    b.on_hint_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        if data::answer_question(&entry, &picked, cx) {
                                            state.update(cx, |st, _| st.picked.remove(&id));
                                        }
                                    })
                                })
                                .when(active.is_none(), |b| b.opacity(0.5).cursor_default());
                            buttons.push(
                                ui::disabled(button, active.is_none())
                                    .test_support()
                                    .into_any_element(),
                            );
                        }
                        buttons
                    }
                    Kind::Fix { review, .. } => {
                        let merge = entry.clone();
                        let dismiss = entry.clone();
                        let mut buttons = vec![open_button(("needs.diffFix", i), "Diff", open, cx)];
                        if online {
                            buttons.insert(
                                0,
                                ui::quiet_button(("needs.dismissFix", i), "Dismiss", cx)
                                    .test_support()
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        data::act_on_fix(&dismiss, false, cx);
                                    })
                                    .into_any_element(),
                            );
                        }
                        if online && review.mergeable {
                            buttons.push(
                                ui::primary_button(("needs.mergeFix", i), "Merge fix", cx)
                                    .test_support()
                                    .h(segment::height())
                                    .on_hint_click(move |_, _, cx| {
                                        cx.stop_propagation();
                                        data::act_on_fix(&merge, true, cx);
                                    })
                                    .into_any_element(),
                            );
                        }
                        buttons
                    }
                }),
        )
        .into_any_element()
}

pub(super) fn question_choices(
    question: &Question,
    picked: Option<&str>,
    id: &'static str,
    select: impl Fn(String, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(question.question.clone())
        .child(div().flex().flex_wrap().gap(space::SM).children(
            question.options.iter().enumerate().map(|(i, option)| {
                let on = picked == Some(option.label.as_str());
                let (label, select) = (option.label.clone(), select.clone());
                crate::util::option_chip((id, i), option, on, false, None, cx)
                    .test_support()
                    .on_hint_click(move |_, _, cx| {
                        cx.stop_propagation();
                        select(label.clone(), cx);
                    })
            }),
        ))
        .into_any_element()
}

fn open_button(
    id: (&'static str, usize),
    label: &'static str,
    entry: Entry,
    cx: &App,
) -> AnyElement {
    ui::quiet_button(id, label, cx)
        .test_support()
        .h(segment::height())
        .on_hint_click(move |_, _, cx| {
            cx.stop_propagation();
            waiting::open(&entry, cx);
        })
        .into_any_element()
}

fn card_head(
    title: &'static str,
    pill: Option<AnyElement>,
    meta: String,
    signal: Signal,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .w_full()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .gap(space::MD)
        .child(ui::signal_dot(signal, cx))
        .child(
            div()
                .flex_none()
                .whitespace_nowrap()
                .text_size(text::body())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title),
        )
        .children(pill)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(meta),
        )
        .into_any_element()
}

fn mission_card(
    group: &'static str,
    i: usize,
    card: &MissionCard,
    focused: bool,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let id = card.session_id.clone();
    let detail = card.merge_summary.as_deref().unwrap_or(&card.foot_left);
    let show_pill = !(card.pill_signal == Signal::Neutral && card.pill_label == "No activity");
    ui::card_button(SharedString::from(format!("overview.{group}.{i}")), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(card.title.clone())
        .aria_description(format!("{} · {} · {detail}", card.pill_label, card.line2))
        .aria_selected(focused)
        .flex_col()
        .items_stretch()
        .gap(space::XS)
        .px(space::LG)
        .py(space::MD)
        .when(focused, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .on_hint_click(move |_, w, cx| super::popups::open_mission_peek(id.clone(), w, cx))
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::MD)
                .child(ui::signal_dot(card.signal, cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::title())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child(card.title.clone()),
                )
                .when(show_pill, |d| {
                    d.child(
                        ui::signal_pill(
                            "overview.pill",
                            card.pill_signal,
                            card.pill_label.clone(),
                            cx,
                        )
                        .test_support()
                        .aria_label(card.pill_label.clone()),
                    )
                }),
        )
        .child(
            div()
                .truncate()
                .font_family(mono(cx))
                .text_size(text::small())
                .text_color(t.muted)
                .child(card.line2.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .text_size(text::label())
                .text_color(t.muted)
                .child(div().min_w_0().child(detail.to_owned()))
                .when(!card.foot_right.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .font_family(mono(cx))
                            .child(card.foot_right.clone()),
                    )
                }),
        )
        .into_any_element()
}
