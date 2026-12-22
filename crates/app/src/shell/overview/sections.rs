use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    StatefulInteractiveElement, Styled, div, prelude::FluentBuilder,
};
use kernel::calls::Machine;
use kernel::waiting::Entry;
use kernel::workspace::Workspace;

use super::super::data::MissionCard;
use super::super::popups::section_label;
use super::{OverviewState, mission_card, waiting_card};
use crate::{actions, keymap, sessions, waiting};
use ui::key_hints::HintClick;
use ui::theme::{control, mono, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(super) fn header(
    waiting_count: usize,
    ready_count: usize,
    live_turns_count: usize,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let heading = Workspace::get(cx)
        .name(cx)
        .map_or_else(|| "Overview".into(), |name| format!("Overview · {name}"));
    let mut parts = Vec::new();
    if waiting_count > 0 {
        parts.push(format!("{waiting_count} waiting for you"));
    }
    if ready_count > 0 {
        parts.push(format!("{ready_count} ready for review"));
    }
    if live_turns_count > 0 {
        parts.push(format!(
            "{live_turns_count} {} running",
            if live_turns_count == 1 {
                "turn"
            } else {
                "turns"
            },
        ));
    }
    let summary = (!parts.is_empty()).then(|| parts.join(" · "));

    div()
        .flex()
        .min_w_0()
        .items_center()
        .justify_between()
        .gap(space::LG)
        .child(
            div()
                .flex()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .items_center()
                .gap(space::MD)
                .child(
                    div()
                        .id("overview.heading")
                        .test_support()
                        .aria_label(heading.clone())
                        .min_w_0()
                        .truncate()
                        .text_size(text::page())
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(t.fg)
                        .tooltip(ui::tooltip::for_text(heading.clone()))
                        .child(heading),
                )
                .when_some(summary, |row, summary| {
                    row.child(
                        div()
                            .id("overview.summary")
                            .test_support()
                            .aria_label(summary.clone())
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .tooltip(ui::tooltip::for_text(summary.clone()))
                            .child(summary),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .when(Workspace::get(cx).id().is_some(), |row| {
                    row.child(
                        ui::quiet_button("overview.finish", "Finish work…", cx)
                            .test_support()
                            .relative()
                            .child(ui::anchor("overview.finish"))
                            .on_hint_click(|_, w, cx| sessions::finish::open(None, w, cx)),
                    )
                    .child(
                        ui::quiet_button("overview.history", "Work history", cx)
                            .test_support()
                            .relative()
                            .child(ui::anchor("overview.history"))
                            .on_hint_click(|_, w, cx| sessions::finish::history(w, cx)),
                    )
                })
                .child(dispatch_button(cx)),
        )
        .into_any_element()
}

fn dispatch_button(cx: &App) -> AnyElement {
    let t = theme(cx);
    let switch_chord = keymap::chord_for("session.switch", cx);
    ui::pressable("overview.dispatch")
        .test_support()
        .relative()
        .role(Role::Button)
        .tab_index(0)
        .aria_label("Jump to session or tab")
        .aria_description(switch_chord.clone())
        .h(segment::height())
        .px(space::MD)
        .gap(space::SM)
        .rounded(radius::ITEM)
        .bg(t.card)
        .text_size(text::small())
        .text_color(t.muted)
        .hover(|s| s.bg(t.card_hover).text_color(t.fg))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .tooltip(ui::tooltip::for_text("Find a session, chat, tab, or !123…"))
        .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.switch"))
        .child(Icon::Search.size(control::ICON))
        .child("Jump…")
        .when(!switch_chord.is_empty(), |b| {
            b.child(ui::kbd(switch_chord, cx))
        })
        .child(ui::anchor("overview.dispatch"))
        .into_any_element()
}

pub(super) fn needs_section(
    waiting: &[Entry],
    attention: &[sessions::attention::MissionAttention],
    state: &Entity<OverviewState>,
    cx: &App,
) -> Option<AnyElement> {
    if waiting.is_empty() && attention.is_empty() {
        return None;
    }
    let t = theme(cx);
    let jump_chord = keymap::chord_for("waiting.show", cx);
    let show_machine = waiting::has_remote(cx);
    let filter = show_machine
        .then(|| state.read(cx).machine_filter.clone())
        .flatten();
    let filtered: Vec<&Entry> = waiting
        .iter()
        .filter(|e| waiting::matches_machine(e, filter.as_ref()))
        .collect();
    let extra: Vec<_> = attention
        .iter()
        .filter(|r| filter.as_ref().is_none_or(|m| m == &r.scope.machine))
        .collect();
    let count = filtered.len() + extra.len();
    let hint = if jump_chord.is_empty() {
        String::new()
    } else {
        format!("{jump_chord} from any screen")
    };
    let heading = match &filter {
        Some(machine) => format!(
            "Needs you · {} · {}",
            waiting::machine_label(machine, cx),
            count
        ),
        None if show_machine => format!("Needs you · All machines · {count}"),
        None => format!("Needs you · {count}"),
    };
    let list = if count == 0
        && let Some(machine) = &filter
    {
        needs_empty_filter(machine, state, cx)
    } else {
        needs_groups(filtered, extra, show_machine, state, cx)
    };
    Some(
        div()
            .id("overview.needs")
            .test_support()
            .role(Role::Group)
            .aria_label(heading.clone())
            .when_some(state.read(cx).needs_focus.as_ref(), |d, focus| {
                d.track_focus(focus)
            })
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
            .into_any_element(),
    )
}

fn needs_empty_filter(machine: &Machine, state: &Entity<OverviewState>, cx: &App) -> AnyElement {
    let t = theme(cx);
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
                .role(Role::Button)
                .aria_label("Show all machines")
                .tab_index(0)
                .on_hint_click(move |_, window, cx| {
                    state.update(cx, |s, cx| {
                        s.machine_filter = None;
                        let focus = s.needs_focus.get_or_insert_with(|| cx.focus_handle());
                        focus.focus(window, cx);
                        cx.notify();
                    });
                }),
        )
        .into_any_element()
}

fn needs_groups(
    filtered: Vec<&Entry>,
    extra: Vec<&sessions::attention::MissionAttention>,
    show_machine: bool,
    state: &Entity<OverviewState>,
    cx: &App,
) -> AnyElement {
    let mut groups = std::collections::BTreeMap::<_, Vec<_>>::new();
    for (i, entry) in filtered.into_iter().enumerate() {
        let owner = waiting::owner(entry, cx).map(|(ws, id)| {
            (
                entry
                    .scope
                    .clone()
                    .unwrap_or_else(|| kernel::calls::ScopeId::local(ws)),
                id,
            )
        });
        let name = owner.map_or_else(
            || ("Workspace".into(), String::new()),
            |(scope, id)| {
                (
                    sessions::attention::mission_name(&scope, &id, cx),
                    scope.ui_key("", &[&id]),
                )
            },
        );
        groups
            .entry(name)
            .or_default()
            .push(waiting_card(i, entry, show_machine, state, cx));
    }
    for row in extra {
        groups
            .entry((
                sessions::attention::mission_name(&row.scope, &row.session, cx),
                row.scope.ui_key("", &[&row.session]),
            ))
            .or_default()
            .push(row.row(cx));
    }
    div()
        .flex()
        .flex_col()
        .gap(space::SM)
        .children(groups.into_iter().map(|((name, _), rows)| {
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(section_label(name, cx))
                .children(rows)
        }))
        .into_any_element()
}

fn mission_grid(
    group: &'static str,
    cards: &[MissionCard],
    two_col: bool,
    focused_card: Option<&str>,
    cx: &App,
) -> AnyElement {
    let cols = if two_col { 2 } else { 1 };
    div()
        .grid()
        .grid_cols(cols)
        .gap(space::MD)
        .children(cards.iter().enumerate().map(|(i, c)| {
            let focused = focused_card == Some(c.session_id.as_str());
            mission_card(group, i, c, focused, cx)
        }))
        .into_any_element()
}

pub(super) fn ready_section(
    ready: &[MissionCard],
    two_col: bool,
    focused_card: Option<&str>,
    cx: &App,
) -> Option<AnyElement> {
    (!ready.is_empty()).then(|| {
        let heading = format!("Ready for review · {}", ready.len());
        div()
            .id("overview.ready")
            .test_support()
            .aria_label(heading.clone())
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(space::SM)
                    .child(ui::signal_dot(Signal::Ready, cx))
                    .child(section_label(heading, cx)),
            )
            .child(mission_grid("ready", ready, two_col, focused_card, cx))
            .into_any_element()
    })
}

pub(super) fn working_section(
    working: &[MissionCard],
    two_col: bool,
    focused_card: Option<&str>,
    cx: &App,
) -> Option<AnyElement> {
    (!working.is_empty()).then(|| {
        div()
            .id("overview.working")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::MD)
            .child(section_label(
                format!("Open sessions · {}", working.len()),
                cx,
            ))
            .child(mission_grid("working", working, two_col, focused_card, cx))
            .into_any_element()
    })
}

pub(super) fn empty_missions_card(cx: &App) -> AnyElement {
    let t = theme(cx);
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
        .into_any_element()
}
