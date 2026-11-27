//! The Overview page in the center zone: Needs you (asks, ready Council fixes, stale docs with
//! inline actions), 3-line mission cards grouped "Ready to accept" and "Working", and the
//! floating ⌘K dispatch bar triggering the existing switcher.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;

use detached_core::docs::Need;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Entity, EntityId, FontWeight, InteractiveElement, IntoElement, ParentElement,
    Role, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::council::fixes;
use kernel::doc::{Doc, Location};
use kernel::session::Answer;
use kernel::workspace::Workspace;

use super::data::{MissionCard, ReadyFix, StaleDoc, WaitingItem, WaitingKind};
use super::rails::section_label;
use crate::ui::theme::{control, mono, rail, segment};
use crate::ui::{self, Icon, Signal, radius, space, text, theme};
use crate::{actions, chat, council, keymap, sessions};

/// View-only state for the Overview page (selected question chip, ignored stale docs).
#[derive(Default)]
pub(super) struct OverviewState {
    pub picked: HashMap<(EntityId, usize), String>,
    pub ignored_docs: HashSet<(String, String)>,
}

pub(super) fn render(
    waiting: &[WaitingItem],
    ready: &[MissionCard],
    working: &[MissionCard],
    live_turns_count: usize,
    two_col: bool,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let jump_chord = keymap::chord_for("needs.jump", cx);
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
                        .text_size(text::PAGE)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .child("Overview"),
                )
                .child(
                    div()
                        .id("overview.summary")
                        .test_support()
                        .aria_label(summary.clone())
                        .text_size(text::SMALL)
                        .text_color(t.muted)
                        .child(summary),
                ),
        )
        .child(
            ui::quiet_button("overview.jump", "Jump to next waiting", cx)
                .test_support()
                .h(segment::HEIGHT)
                .gap(space::SM)
                .on_click(|_, w, cx| actions::dispatch(w, cx, "needs.jump"))
                .when(!jump_chord.is_empty(), |b| b.child(ui::kbd(jump_chord.clone(), cx))),
        );

    let needs_section = (!waiting.is_empty()).then(|| {
        let hint = if jump_chord.is_empty() {
            String::new()
        } else {
            format!("{jump_chord} from any screen")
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
                            .child(section_label(format!("Needs you · {}", waiting.len()), cx)),
                    )
                    .when(!hint.is_empty(), |h| {
                        h.child(
                            div()
                                .font_family(mono(cx))
                                .text_size(text::LABEL)
                                .text_color(t.muted)
                                .child(hint),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(space::SM)
                    .children(
                        waiting
                            .iter()
                            .enumerate()
                            .map(|(i, item)| waiting_card(i, item, state, cx)),
                    ),
            )
    });

    let cols = if two_col { 2 } else { 1 };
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
            .child(
                div()
                    .grid()
                    .grid_cols(cols)
                    .gap(space::MD)
                    .children(ready.iter().enumerate().map(|(i, c)| mission_card("ready", i, c, cx))),
            )
    });

    let working_section = (!working.is_empty()).then(|| {
        div()
            .id("overview.working")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(section_label(format!("Working · {}", working.len()), cx))
            .child(
                div()
                    .grid()
                    .grid_cols(cols)
                    .gap(space::MD)
                    .children(
                        working
                            .iter()
                            .enumerate()
                            .map(|(i, c)| mission_card("working", i, c, cx)),
                    ),
            )
    });

    let empty_missions = (waiting.is_empty() && ready.is_empty() && working.is_empty()).then(|| {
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
                            .text_size(text::BODY)
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(t.fg)
                            .child("All quiet"),
                    )
                    .child(
                        div()
                            .text_size(text::SMALL)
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
                            .h(segment::HEIGHT)
                            .on_click(|_, w, cx| {
                                sessions::select(detached_core::sessions::MAIN, w, cx)
                            }),
                    )
                    .child(
                        ui::primary_button("overview.newMission", "New mission", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .on_click(|_, w, cx| actions::dispatch(w, cx, "session.new")),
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
                .on_click(|_, w, cx| actions::dispatch(w, cx, "session.switch"))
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
                        .text_size(text::BODY)
                        .text_color(t.muted)
                        .child("Jump to session, file, !123, or type a new mission…"),
                )
                .when(!switch_chord.is_empty(), |b| b.child(ui::kbd(switch_chord, cx)))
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
                .children(empty_missions),
        )
        .child(dispatch)
        .into_any_element()
}

fn waiting_card(
    i: usize,
    item: &WaitingItem,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let meta = format!("{} · {}", item.session_label, item.repo_name);
    let (body, actions_el): (AnyElement, AnyElement) = match &item.kind {
        WaitingKind::Permission {
            session,
            item: item_ix,
            provider,
            tool,
            input,
            scope,
            ..
        } => {
            let item_ix = *item_ix;
            let (s_deny, s_always, s_allow) = (session.clone(), session.clone(), session.clone());
            let body = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(card_head(format!("{provider} asks to run {tool}"), meta, cx))
                .when(!input.is_empty(), |b| {
                    b.child(
                        ui::card_inset(div(), cx)
                            .px(space::MD)
                            .py(space::SM)
                            .font_family(mono(cx))
                            .text_size(text::LABEL)
                            .text_color(t.fg)
                            .child(input.clone()),
                    )
                })
                .child(
                    div()
                        .text_size(text::LABEL)
                        .text_color(t.muted)
                        .child(scope.clone()),
                )
                .into_any_element();
            let acts = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .child(
                    ui::quiet_button(("needs.deny", i), "Deny", cx)
                        .test_support()
                        .h(segment::HEIGHT)
                        .on_click(move |_, _, cx| {
                            s_deny.update(cx, |s, cx| s.answer(item_ix, Answer::Rejected, cx));
                        }),
                )
                .child(
                    ui::quiet_button(("needs.always", i), "Always", cx)
                        .test_support()
                        .h(segment::HEIGHT)
                        .on_click(move |_, _, cx| {
                            s_always.update(cx, |s, cx| s.answer(item_ix, Answer::Always, cx));
                        }),
                )
                .child(
                    ui::primary_button(("needs.allow", i), "Allow once", cx)
                        .test_support()
                        .h(segment::HEIGHT)
                        .px(space::LG)
                        .on_click(move |_, _, cx| {
                            s_allow.update(cx, |s, cx| s.answer(item_ix, Answer::Once, cx));
                        }),
                )
                .into_any_element();
            (body, acts)
        }
        WaitingKind::Question {
            session,
            item: item_ix,
            chat: chat_ref,
            provider,
            questions,
        } => {
            let item_ix = *item_ix;
            let key = (session.entity_id(), item_ix);
            let first_q = questions.first();
            let picked = state
                .read(cx)
                .picked
                .get(&key)
                .cloned()
                .or_else(|| first_q.and_then(|q| q.options.first().map(|o| o.label.clone())));
            let chips = first_q.map(|q| {
                let state = state.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .gap(space::SM)
                    .pt(space::XXS)
                    .children(q.options.iter().enumerate().map(|(oi, opt)| {
                        let selected = picked.as_deref() == Some(opt.label.as_str());
                        let label = opt.label.clone();
                        let state = state.clone();
                        ui::pressable(SharedString::from(format!("needs.opt.{i}.{oi}")))
                            .test_support()
                            .role(Role::RadioButton)
                            .aria_label(label.clone())
                            .aria_selected(selected)
                            .h(segment::HEIGHT)
                            .px(space::MD)
                            .rounded(radius::PILL)
                            .bg(if selected { t.active_bg } else { t.card_inset })
                            .when(selected, |c| {
                                c.shadow(vec![ui::marker(cx)])
                                    .font_weight(FontWeight::SEMIBOLD)
                            })
                            .when(!selected, |c| c.hover(|s| s.bg(t.hover)))
                            .text_size(text::LABEL)
                            .text_color(t.fg)
                            .on_click(move |_, _, cx| {
                                state.update(cx, |st, cx| {
                                    st.picked.insert(key, label.clone());
                                    cx.notify();
                                });
                            })
                            .child(opt.label.clone())
                    }))
            });
            let body = div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(card_head(format!("{provider} has a question"), meta, cx))
                .when_some(first_q, |b, q| {
                    b.child(
                        div()
                            .text_size(text::SMALL)
                            .text_color(t.fg)
                            .child(q.question.clone()),
                    )
                })
                .children(chips)
                .into_any_element();

            let open_chat = chat_ref.clone();
            let sess_send = session.clone();
            let q_header = first_q.map(|q| q.question.clone()).unwrap_or_default();
            let answer_val = picked.unwrap_or_default();
            let acts = div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .when_some(open_chat, |a, (repo, n)| {
                    a.child(
                        ui::quiet_button(("needs.openChat", i), "Open chat", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .on_click(move |_, _, cx| chat::foreground(repo.clone(), n, cx)),
                    )
                })
                .when(!answer_val.is_empty(), |a| {
                    a.child(
                        ui::primary_button(("needs.answer", i), "Send answer", cx)
                            .test_support()
                            .h(segment::HEIGHT)
                            .px(space::LG)
                            .on_click(move |_, _, cx| {
                                let mut map = BTreeMap::new();
                                map.insert(q_header.clone(), answer_val.clone());
                                sess_send.update(cx, |s, cx| {
                                    s.answer_questions(item_ix, map, cx)
                                });
                            }),
                    )
                })
                .into_any_element();
            (body, acts)
        }
        WaitingKind::CouncilFix(fix) => council_fix_card(i, fix, cx),
        WaitingKind::StaleDoc(doc) => stale_doc_card(i, doc, state, cx),
    };

    ui::card(div(), cx)
        .id(("overview.need", i))
        .test_support()
        .flex()
        .items_start()
        .gap(space::LG)
        .px(space::XL)
        .py(space::LG)
        .child(body)
        .child(actions_el)
        .into_any_element()
}

fn council_fix_card(i: usize, fix: &ReadyFix, cx: &App) -> (AnyElement, AnyElement) {
    let t = theme(cx);
    let meta = format!("{} · {} · {}", fix.session_label, fix.repo_name, fix.branch);
    let body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(card_head(
            format!("Council fix ready · {}", fix.finding),
            meta,
            cx,
        ))
        .child(
            div()
                .text_size(text::SMALL)
                .text_color(t.fg)
                .child(fix.title.clone()),
        )
        .into_any_element();

    let d_fix = fix.clone();
    let v_fix = fix.clone();
    let m_fix = fix.clone();
    let acts = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .child(
            ui::quiet_button(("needs.dismissFix", i), "Dismiss", cx)
                .test_support()
                .h(segment::HEIGHT)
                .on_click(move |_, _, cx| {
                    let ids = [
                        d_fix.repo.as_str(),
                        d_fix.task.as_str(),
                        d_fix.round.as_str(),
                        d_fix.finding.as_str(),
                    ];
                    let task = fixes::discard(ids, PathBuf::from(&d_fix.tree), cx);
                    cx.spawn(async move |cx| {
                        if let Err(e) = task.await {
                            cx.update(|cx| {
                                Activity::global(cx)
                                    .update(cx, |a, cx| a.say(e.to_string(), true, cx));
                            });
                        }
                    })
                    .detach();
                }),
        )
        .child(
            ui::quiet_button(("needs.diffFix", i), "Diff", cx)
                .test_support()
                .h(segment::HEIGHT)
                .on_click(move |_, w, cx| {
                    super::enter_session(w, cx);
                    council::show_finding(
                        &v_fix.repo,
                        &v_fix.task,
                        &v_fix.round,
                        Some(&v_fix.finding),
                        cx,
                    );
                }),
        )
        .child(
            ui::primary_button(("needs.mergeFix", i), "Merge fix", cx)
                .test_support()
                .h(segment::HEIGHT)
                .px(space::LG)
                .on_click(move |_, _, cx| {
                    let ids = [
                        m_fix.repo.as_str(),
                        m_fix.task.as_str(),
                        m_fix.round.as_str(),
                        m_fix.finding.as_str(),
                    ];
                    let task =
                        fixes::merge(ids, m_fix.subject.clone(), m_fix.branch.clone(), false, cx);
                    cx.spawn(async move |cx| {
                        let res = task.await;
                        cx.update(|cx| match res {
                            Ok(()) => Activity::global(cx)
                                .update(cx, |a, cx| a.say("Council fix merged", false, cx)),
                            Err(e) => Activity::global(cx)
                                .update(cx, |a, cx| a.say(e.to_string(), true, cx)),
                        });
                    })
                    .detach();
                }),
        )
        .into_any_element();

    (body, acts)
}

fn stale_doc_card(
    i: usize,
    doc: &StaleDoc,
    state: &Entity<OverviewState>,
    cx: &App,
) -> (AnyElement, AnyElement) {
    let t = theme(cx);
    let meta = format!("{} · {}", doc.session_label, doc.repo_name);
    let s = if doc.newer_count == 1 { "" } else { "s" };
    let detail = if doc.latest_subject.is_empty() {
        format!("{} newer commit{s} in covered files.", doc.newer_count)
    } else {
        format!(
            "{} newer commit{s} in covered files (latest: {}).",
            doc.newer_count, doc.latest_subject
        )
    };
    let body = div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(card_head(format!("Stale doc · {}", doc.path), meta, cx))
        .child(
            div()
                .text_size(text::SMALL)
                .text_color(t.muted)
                .child(detail),
        )
        .into_any_element();

    let (ig_repo, ig_path, ig_state) = (doc.repo.clone(), doc.path.clone(), state.clone());
    let (op_repo, op_path) = (doc.repo.clone(), doc.path.clone());
    let (up_repo, up_name, up_path, up_covers) = (
        doc.repo.clone(),
        doc.repo_name.clone(),
        doc.path.clone(),
        doc.covers.clone(),
    );
    let acts = div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::XS)
        .child(
            ui::quiet_button(("needs.ignoreDoc", i), "Ignore", cx)
                .test_support()
                .h(segment::HEIGHT)
                .on_click(move |_, _, cx| {
                    ig_state.update(cx, |st, cx| {
                        st.ignored_docs.insert((ig_repo.clone(), ig_path.clone()));
                        cx.notify();
                    });
                }),
        )
        .child(
            ui::quiet_button(("needs.openDoc", i), "Open", cx)
                .test_support()
                .h(segment::HEIGHT)
                .on_click(move |_, w, cx| {
                    super::enter_session(w, cx);
                    Workspace::global(cx).update(cx, |ws, cx| {
                        ws.show(
                            Doc::File(Location {
                                repo: op_repo.clone(),
                                rev: None,
                                path: op_path.clone(),
                                line: None,
                                doc: None,
                            }),
                            cx,
                        );
                    });
                }),
        )
        .child(
            ui::primary_button(("needs.updateDoc", i), "Update doc", cx)
                .test_support()
                .h(segment::HEIGHT)
                .px(space::LG)
                .on_click(move |_, w, cx| {
                    let need = Need {
                        doc: up_path.clone(),
                        section: "all sections",
                        files: up_covers.clone(),
                    };
                    let prompt = kernel::docs::prompt(&up_name, &[need]);
                    super::enter_session(w, cx);
                    chat::ask(up_repo.clone(), prompt, cx);
                }),
        )
        .into_any_element();

    (body, acts)
}

fn card_head(title: String, meta: String, cx: &App) -> AnyElement {
    let t = theme(cx);
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap(space::MD)
        .child(ui::signal_dot(Signal::Wait, cx))
        .child(
            div()
                .text_size(text::BODY)
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.fg)
                .child(title),
        )
        .child(
            div()
                .font_family(mono(cx))
                .text_size(text::LABEL)
                .text_color(t.muted)
                .child(meta),
        )
        .into_any_element()
}

fn mission_card(group: &'static str, i: usize, card: &MissionCard, cx: &App) -> AnyElement {
    let t = theme(cx);
    let id = card.session_id.clone();
    ui::card_button(SharedString::from(format!("overview.{group}.{i}")), cx)
        .test_support()
        .role(Role::Button)
        .aria_label(card.title.clone())
        .aria_description(card.line2.clone())
        .flex_col()
        .items_stretch()
        .gap(space::SM)
        .px(space::XL)
        .py(space::LG)
        .on_click(move |_, w, cx| sessions::select(&id, w, cx))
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
                        .text_size(text::TITLE)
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
                .text_size(text::SMALL)
                .text_color(t.muted)
                .child(card.line2.clone()),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(space::MD)
                .text_size(text::LABEL)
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

/// Jumps to the first waiting item when already on Overview.
pub(super) fn open_waiting(item: &WaitingItem, window: &mut Window, cx: &mut App) {
    match &item.kind {
        WaitingKind::Permission { chat: Some((repo, n)), .. }
        | WaitingKind::Question { chat: Some((repo, n)), .. } => {
            super::enter_session(window, cx);
            chat::foreground(repo.clone(), *n, cx);
        }
        WaitingKind::Permission { .. } | WaitingKind::Question { .. } => {
            if let Some(sid) = &item.session_id {
                sessions::select(sid, window, cx);
            }
        }
        WaitingKind::CouncilFix(fix) => {
            super::enter_session(window, cx);
            council::show_finding(&fix.repo, &fix.task, &fix.round, Some(&fix.finding), cx);
        }
        WaitingKind::StaleDoc(doc) => {
            super::enter_session(window, cx);
            Workspace::global(cx).update(cx, |ws, cx| {
                ws.show(
                    Doc::File(Location {
                        repo: doc.repo.clone(),
                        rev: None,
                        path: doc.path.clone(),
                        line: None,
                        doc: None,
                    }),
                    cx,
                );
            });
        }
    }
}
