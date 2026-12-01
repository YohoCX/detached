//! The Overview page in the center zone: Needs you (asks, ready Council fixes, stale docs with
//! inline actions), 3-line mission cards grouped "Ready to accept" and "Working", and the
//! floating ⌘K dispatch bar triggering the existing switcher.

use std::collections::{HashMap, HashSet};

use detached_core::backend::Question;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::session::{Answer, Item};
use kernel::waiting::{Entry, Kind};

use super::data::{self, MissionCard};
use super::rails::section_label;
use crate::ui::key_hints::HintClick;
use crate::ui::theme::{control, mono, rail, segment};
use crate::ui::{self, Icon, Signal, radius, space, text, theme};
use crate::{actions, chat, keymap, sessions, util, waiting};

#[derive(Default)]
pub(super) struct OverviewState {
    picked: HashMap<String, String>,
    expanded_docs: HashSet<String>,
    pub ignored_docs: HashMap<String, HashSet<String>>,
    pub machine_filter: Option<Machine>,
    pub focused_card: Option<String>,
    pub anchored_event: Option<String>,
}

pub(super) fn render(
    waiting: &[Entry],
    ready: &[MissionCard],
    working: &[MissionCard],
    live_turns_count: usize,
    two_col: bool,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let jump_chord = keymap::chord_for("waiting.show", cx);
    let summary = format!(
        "{} waiting for you · {} ready to accept · {} turns running",
        waiting.len(),
        ready.len(),
        live_turns_count,
    );

    let head = div()
        .flex()
        .items_center()
        .justify_between()
        .gap(space::LG)
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::XXS)
                .child(
                    div()
                        .text_size(text::page())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child("Overview"),
                )
                .child(
                    div()
                        .id("overview.summary")
                        .test_support()
                        .aria_label(summary.clone())
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(summary),
                ),
        )
        .child(
            ui::quiet_button("overview.jump", "Needs you", cx)
                .test_support()
                .h(segment::height())
                .gap(space::SM)
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "waiting.show"))
                .when(!jump_chord.is_empty(), |b| {
                    b.child(ui::kbd(jump_chord.clone(), cx))
                }),
        );

    let show_machine = waiting::has_remote(cx);
    let filter = show_machine
        .then(|| state.read(cx).machine_filter.clone())
        .flatten();
    let filtered: Vec<&Entry> = waiting
        .iter()
        .filter(|e| waiting::matches_machine(e, filter.as_ref()))
        .collect();

    let needs_section = (!waiting.is_empty()).then(|| {
        let hint = if jump_chord.is_empty() {
            String::new()
        } else {
            format!("{jump_chord} from any screen")
        };
        let heading = match &filter {
            Some(machine) => format!(
                "Needs you · {} · {}",
                waiting::machine_label(machine, cx),
                filtered.len()
            ),
            None if show_machine => format!("Needs you · All machines · {}", filtered.len()),
            None => format!("Needs you · {}", filtered.len()),
        };
        let list = if filtered.is_empty()
            && let Some(machine) = &filter
        {
            let state = state.clone();
            ui::card(div(), cx)
                .id("overview.needs.emptyFilter")
                .test_support()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .px(space::XL)
                .py(space::LG)
                .child(
                    div()
                        .text_size(text::small())
                        .text_color(t.muted)
                        .child(format!(
                            "No waiting items on {}.",
                            waiting::machine_label(machine, cx)
                        )),
                )
                .child(
                    ui::quiet_button("overview.needs.showAll", "Show all machines", cx)
                        .test_support()
                        .h(segment::height())
                        .on_click(move |_, _, cx| {
                            state.update(cx, |s, cx| {
                                s.machine_filter = None;
                                cx.notify();
                            });
                        }),
                )
                .into_any_element()
        } else {
            let expanded_docs = &state.read(cx).expanded_docs;
            let groups = waiting::groups(filtered);
            let mut cards = 0;
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .children(
                    groups
                        .iter()
                        .flat_map(|group| waiting::rows(group, expanded_docs))
                        .map(|row| match row {
                            waiting::Row::Card(entry) => {
                                let card = waiting_card(cards, entry, show_machine, state, cx);
                                cards += 1;
                                card
                            }
                            waiting::Row::More {
                                lead,
                                extra,
                                expanded,
                            } => {
                                let repo = waiting::repo_key(lead);
                                let state = state.clone();
                                waiting::doc_toggle(
                                    SharedString::from(row.key()),
                                    extra,
                                    expanded,
                                    false,
                                    cx,
                                )
                                .test_support()
                                .tab_index(0)
                                .on_hint_click(move |_, _, cx| {
                                    state.update(cx, |s, cx| {
                                        if !s.expanded_docs.remove(&repo) {
                                            s.expanded_docs.insert(repo.clone());
                                        }
                                        cx.notify();
                                    });
                                })
                                .into_any_element()
                            }
                        }),
                )
                .into_any_element()
        };
        div()
            .id("overview.needs")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(space::SM)
                            .child(ui::signal_dot(Signal::Wait, cx))
                            .child(section_label(heading, cx)),
                    )
                    .when(!hint.is_empty(), |h| {
                        h.child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(hint),
                        )
                    }),
            )
            .child(list)
    });

    let cols = if two_col { 2 } else { 1 };
    let focused_card = state.read(cx).focused_card.clone();
    let ready_section = (!ready.is_empty()).then(|| {
        div()
            .id("overview.ready")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(Signal::Ready, cx))
                    .child(section_label(
                        format!("Ready to accept · {}", ready.len()),
                        cx,
                    )),
            )
            .child(div().grid().grid_cols(cols).gap(space::MD).children(
                ready.iter().enumerate().map(|(i, c)| {
                    let focused = focused_card.as_deref() == Some(c.session_id.as_str());
                    mission_card("ready", i, c, focused, cx)
                }),
            ))
    });

    let working_section = (!working.is_empty()).then(|| {
        div()
            .id("overview.working")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(section_label(format!("Working · {}", working.len()), cx))
            .child(div().grid().grid_cols(cols).gap(space::MD).children(
                working.iter().enumerate().map(|(i, c)| {
                    let focused = focused_card.as_deref() == Some(c.session_id.as_str());
                    mission_card("working", i, c, focused, cx)
                }),
            ))
    });

    let chats = chat::open(cx);
    let working_chats = chat_rows(
        "Working chats",
        "overview.workingChats",
        chat::State::Working,
        &chats,
        cx,
    );
    let done_chats = chat_rows(
        "Done chats",
        "overview.doneChats",
        chat::State::Done,
        &chats,
        cx,
    );
    let empty_missions = (waiting.is_empty()
        && ready.is_empty()
        && working.is_empty()
        && working_chats.is_none()
        && done_chats.is_none())
    .then(|| {
        ui::card(div(), cx)
            .id("overview.empty")
            .test_support()
            .flex()
            .items_center()
            .justify_between()
            .gap(space::LG)
            .px(space::XL)
            .py(space::LG)
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::XXS)
                    .child(
                        div()
                            .text_size(text::body())
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child("All quiet"),
                    )
                    .child(
                        div()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .child("Start a new mission or open Main checkouts from the rail."),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(
                        ui::quiet_button("overview.main", "Main checkouts", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(|_, w, cx| {
                                sessions::select(detached_core::sessions::MAIN, w, cx)
                            }),
                    )
                    .child(
                        ui::primary_button("overview.newMission", "New mission", cx)
                            .test_support()
                            .h(segment::height())
                            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "mission.new")),
                    ),
            )
    });

    let switch_chord = keymap::chord_for("session.switch", cx);
    let everywhere_chord = keymap::chord_for("search.everywhere", cx);
    let dispatch = div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(space::XL)
        .flex()
        .justify_center()
        .px(space::XL)
        .child(
            ui::glass(ui::pressable("overview.dispatch"), cx)
                .test_support()
                .role(Role::Button)
                .aria_label("Jump to session or tab")
                .aria_description(switch_chord.clone())
                .w(rail::DISPATCH)
                .max_w_full()
                .px(space::LG)
                .py(space::MD)
                .gap(space::MD)
                .hover(|s| s.border_color(t.selected_ring))
                .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.switch"))
                .child(
                    div()
                        .text_color(t.muted)
                        .child(Icon::Search.size(control::ICON)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::body())
                        .text_color(t.muted)
                        .child("Jump to session, file, !123, or type a new mission…"),
                )
                .when(!switch_chord.is_empty(), |b| {
                    b.child(ui::kbd(switch_chord, cx))
                })
                .when(!everywhere_chord.is_empty(), |b| {
                    b.child(ui::kbd(everywhere_chord, cx))
                }),
        );

    div()
        .id("overview.page")
        .test_support()
        .relative()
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
                .pt(space::XL)
                .pb(space::PAGE * 2.5)
                .gap(space::XL)
                .child(head)
                .children(needs_section)
                .children(ready_section)
                .children(working_section)
                .children(working_chats)
                .children(done_chats)
                .children(empty_missions),
        )
        .child(dispatch)
        .into_any_element()
}

fn chat_rows(
    title: &'static str,
    id: &'static str,
    state: chat::State,
    chats: &[(String, u32, Entity<chat::Chat>)],
    cx: &App,
) -> Option<AnyElement> {
    let t = theme(cx);
    let rows = chats
        .iter()
        .filter(|(.., chat)| chat.read(cx).state(cx) == state)
        .enumerate()
        .map(|(i, (repo, n, chat_entity))| {
            let chat = chat_entity.read(cx);
            let title = chat::tab_title(repo, *n, cx);
            let workspace = data::workspace_label(chat.owner().map(|(ws, _)| ws), cx);
            let place = chat::chat_place(chat, cx);
            let last = chat.feed(cx).rev().find_map(|(_, item)| match item {
                Item::User(text) | Item::Text(text) => Some(util::clip(text, 240)),
                _ => None,
            });
            let (repo, n) = (repo.clone(), *n);
            ui::card_button((id, i), cx)
                .test_support()
                .aria_label(format!("{title} · {workspace} · {place}"))
                .flex_col()
                .items_start()
                .gap(space::XS)
                .p(space::LG)
                .child(div().font_weight(FontWeight::SEMIBOLD).child(title))
                .children(last.map(|message| {
                    div()
                        .id("overview.chatMessage")
                        .test_support()
                        .aria_label(message.clone())
                        .child(message)
                }))
                .child(
                    div()
                        .text_size(text::label())
                        .text_color(t.muted)
                        .child(format!("{workspace} · {place}")),
                )
                .on_hint_click(move |_, _, cx| chat::foreground(repo.clone(), n, cx))
        })
        .collect::<Vec<_>>();
    (!rows.is_empty()).then(|| {
        div()
            .id(id)
            .test_support()
            .flex()
            .flex_col()
            .gap(space::SM)
            .child(section_label(format!("{title} · {}", rows.len()), cx))
            .children(rows)
            .into_any_element()
    })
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
    let picked = choice.map(|(id, q)| state.read(cx).picked.get(id).unwrap_or(&q.options[0].label));
    let options = choice.zip(picked).map(|((id, question), picked)| {
        let (id, state) = (id.clone(), state.clone());
        question_choices(
            question,
            picked,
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
        } => ask.map(|(tool, _, _)| chat::tool_summary(tool)),
        Kind::Ask { question: true, .. } => ask
            .and_then(|(_, _, questions)| questions.first())
            .filter(|_| choice.is_none())
            .map(|q| q.question.clone()),
        Kind::Fix { review, .. } => Some(review.branch.clone()),
        Kind::Doc { details, .. } => Some(data::stale_detail(details)),
    };
    let open = entry.clone();
    ui::card_button(SharedString::from(key.clone()), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(format!("{label} · {full_detail}"))
        .items_start()
        .gap(space::LG)
        .px(space::XL)
        .py(space::LG)
        .on_hint_click(move |_, w, cx| super::popups::ask_sheet::open(Some(key.clone()), w, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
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
                        ("needs.always", "Always", Answer::Always),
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
                        button
                            .test_support()
                            .h(segment::height())
                            .when(online, |b| {
                                b.on_hint_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    data::answer(&entry, answer, cx);
                                })
                            })
                            .when(!online, |b| b.opacity(0.5).cursor_default())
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
                        if let Some(picked) = picked {
                            let (entry, id, picked, state) =
                                (entry.clone(), id.clone(), picked.clone(), state.clone());
                            buttons.push(
                                ui::primary_button(("needs.answer", i), "Send answer", cx)
                                    .test_support()
                                    .h(segment::height())
                                    .when(online, |b| {
                                        b.on_hint_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            if data::answer_question(&entry, Some(&picked), cx) {
                                                state.update(cx, |st, _| st.picked.remove(&id));
                                            }
                                        })
                                    })
                                    .when(!online, |b| b.opacity(0.5).cursor_default())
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
                    Kind::Doc { path, .. } => {
                        let (repo, path) = (waiting::repo_key(entry), path.clone());
                        let update = entry.clone();
                        vec![
                            ui::quiet_button(("needs.ignoreDoc", i), "Ignore", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, w, cx| {
                                    cx.stop_propagation();
                                    super::ignore_stale_doc(repo.clone(), path.clone(), w, cx);
                                })
                                .into_any_element(),
                            open_button(("needs.openDoc", i), "Open", open, cx),
                            ui::primary_button(("needs.updateDoc", i), "Update doc", cx)
                                .test_support()
                                .h(segment::height())
                                .on_hint_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    data::update_stale_doc(&update, cx);
                                })
                                .into_any_element(),
                        ]
                    }
                }),
        )
        .into_any_element()
}

pub(super) fn question_choices(
    question: &Question,
    picked: &str,
    id: &'static str,
    select: impl Fn(String, &mut App) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(question.question.clone())
        .child(div().flex().flex_wrap().gap(space::SM).children(
            question.options.iter().enumerate().map(|(i, option)| {
                let on = picked == option.label;
                let (label, select) = (option.label.clone(), select.clone());
                ui::pressable((id, i))
                    .test_support()
                    .role(Role::RadioButton)
                    .aria_label(label.clone())
                    .aria_selected(on)
                    .h(segment::height())
                    .px(space::MD)
                    .rounded(radius::PILL)
                    .bg(if on { t.active_bg } else { t.card_inset })
                    .when(on, |d| d.shadow(vec![ui::marker(cx)]))
                    .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                    .on_hint_click(move |_, _, cx| {
                        cx.stop_propagation();
                        select(label.clone(), cx);
                    })
                    .child(option.label.clone())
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
        .flex_wrap()
        .items_center()
        .gap(space::MD)
        .child(ui::signal_dot(signal, cx))
        .child(
            div()
                .text_size(text::body())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title),
        )
        .children(pill)
        .child(
            div()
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
    ui::card_button(SharedString::from(format!("overview.{group}.{i}")), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(card.title.clone())
        .aria_description(card.line2.clone())
        .aria_selected(focused)
        .flex_col()
        .items_stretch()
        .gap(space::SM)
        .px(space::XL)
        .py(space::LG)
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
                .child(ui::signal_pill(
                    card.pill_signal,
                    card.pill_label.clone(),
                    cx,
                )),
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
                .child(div().min_w_0().truncate().child(card.foot_left.clone()))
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
