//! The right rail: Working now, Events and Processes.

use std::cell::Cell;
use std::rc::Rc;

use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
use gpui_kit::{
    AnyElement, App, ClickEvent, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, point, prelude::FluentBuilder,
};
use kernel::calls::ScopeId;
use kernel::proc::{self, State as ProcState};
use kernel::workspace::Workspace;

use super::section_label;
use crate::shell::data::{self, LiveTurn, RailEvent, RailEventKind, RailEvents};
use crate::shell::{self, popups};
use crate::{council, dock, processes, util};
use ui::key_hints::HintClick;
use ui::theme::{control, mono, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

struct ActionFocus {
    handle: FocusHandle,
    _subs: [Subscription; 2],
}

fn action_focus(key: String, window: &mut Window, cx: &mut App) -> (FocusHandle, bool) {
    let state = window.use_keyed_state(SharedString::from(key), cx, |window, cx| {
        let handle = cx.focus_handle().tab_index(0).tab_stop(true);
        let subs = [
            cx.on_focus_in(&handle, window, |_, window, cx| {
                window.refresh();
                cx.notify();
            }),
            cx.on_focus_out(&handle, window, |_, _, window, cx| {
                window.refresh();
                cx.notify();
            }),
        ];
        ActionFocus {
            handle,
            _subs: subs,
        }
    });
    let handle = state.read(cx).handle.clone();
    let focused = handle.is_focused(window);
    (handle, focused)
}

fn stop_activate_key(e: &gpui_kit::KeyDownEvent, _: &mut Window, cx: &mut App) {
    // Overview handles the same keys while the button waits for key-up.
    if !e.keystroke.modifiers.modified() && matches!(e.keystroke.key.as_str(), "enter" | "space") {
        cx.stop_propagation();
    }
}

const ACTIVITY: &str = "shell.right.activity";

/// Whether the right side shows Activity where it could show the mission.
pub(in crate::shell) fn shows_activity(cx: &App) -> bool {
    kernel::ui_state::get(ACTIVITY, cx).unwrap_or(false)
}

pub(in crate::shell) fn right_tabs(activity: bool, live: usize, cx: &App) -> AnyElement {
    div()
        .flex()
        .flex_none()
        .items_center()
        .gap(space::SM)
        .p(space::MD)
        .child(
            ui::segmented(
                "right.tabs",
                &[(false, "Mission"), (true, "Activity")],
                activity,
                |activity, w, cx| {
                    kernel::ui_state::set(ACTIVITY, activity, cx);
                    w.refresh();
                },
                cx,
            )
            .test_support(),
        )
        .when(live > 0, |d| d.child(ui::signal_dot(Signal::Pulse, cx)))
        .into_any_element()
}

pub(in crate::shell) fn right_rail(
    turns: &[LiveTurn],
    events_data: &RailEvents,
    show_all_events: bool,
    anchored_event: Option<&str>,
    rail_width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    let now = util::now();
    let scope = Workspace::get(cx).scope().id().clone();
    let mut procs = proc::all_in(cx, &scope).to_vec();
    procs.sort_by_key(|p| {
        let p = p.read(cx);
        (!p.running(), p.name.clone())
    });
    let older_shown: &[RailEvent] = if show_all_events {
        &events_data.older
    } else {
        &[]
    };
    let has_visible = !events_data.recent.is_empty() || !older_shown.is_empty();
    let has_older = !events_data.older.is_empty();
    let all_clear = turns.is_empty() && procs.is_empty() && !has_visible;
    let read_shown: Vec<RailEvent> = events_data
        .recent
        .iter()
        .chain(older_shown.iter())
        .filter(|e| e.read)
        .cloned()
        .collect();

    let working = (!turns.is_empty()).then(|| {
        let rows: Vec<_> = turns
            .iter()
            .enumerate()
            .map(|(i, turn)| turn_row(i, turn, &scope, window, cx))
            .collect();
        div()
            .id("right.working")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(section_label(format!("Working now · {}", turns.len()), cx))
            .children(rows)
    });

    let all_label = if has_older && show_all_events {
        "Recent"
    } else {
        "All"
    };
    let all_tip: SharedString = if has_older {
        if show_all_events {
            "Hide older resolved events".into()
        } else {
            format!("Show {} older event(s)", events_data.older.len()).into()
        }
    } else {
        "Open full event log".into()
    };
    let events_actions = div()
        .flex()
        .items_center()
        .gap(space::XS)
        .when(!read_shown.is_empty(), |h| {
            let to_clear = read_shown.clone();
            h.child(
                ui::quiet_button("right.events.clear", "Clear", cx)
                    .test_support()
                    .h(segment::height())
                    .tooltip(ui::tooltip::for_text("Dismiss all read events"))
                    .on_hint_click(move |_, w, cx| {
                        data::clear_read_events(&to_clear, cx);
                        w.refresh();
                    }),
            )
        })
        .when(has_older || !events_data.recent.is_empty(), |h| {
            h.child(
                ui::quiet_button("right.events.all", all_label, cx)
                    .test_support()
                    .h(segment::height())
                    .tooltip(ui::tooltip::for_text(all_tip))
                    .on_hint_click(move |_, w, cx| {
                        if has_older {
                            shell::toggle_all_events(w, cx);
                        } else {
                            shell::enter_session(w, cx);
                            dock::open("events", w, cx);
                        }
                    }),
            )
        });

    let events_head = div()
        .flex()
        .items_center()
        .justify_between()
        .child(section_label("Events", cx))
        .child(events_actions);

    let empty_msg = if all_clear {
        if has_older {
            format!(
                "Nothing running and no unread events. {} older under All.",
                events_data.older.len()
            )
        } else {
            "Nothing running and no unread events.".into()
        }
    } else if has_older {
        format!(
            "No recent events. {} older under All.",
            events_data.older.len()
        )
    } else {
        "No unread events.".into()
    };

    let recent_len = events_data.recent.len();
    let recent_rows: Vec<_> = events_data
        .recent
        .iter()
        .enumerate()
        .map(|(i, e)| {
            event_row(
                i,
                e,
                anchored_event == Some(e.id.as_str()),
                rail_width,
                now,
                &scope,
                window,
                cx,
            )
        })
        .collect();
    let older_rows: Vec<_> = if show_all_events {
        older_shown
            .iter()
            .enumerate()
            .map(|(j, e)| {
                event_row(
                    recent_len + j,
                    e,
                    anchored_event == Some(e.id.as_str()),
                    rail_width,
                    now,
                    &scope,
                    window,
                    cx,
                )
            })
            .collect()
    } else {
        Vec::new()
    };
    let events = div()
        .id("right.events")
        .test_support()
        .relative()
        .flex()
        .flex_col()
        .gap(space::XXS)
        .child(events_head)
        .child(ui::anchor("right.events"))
        .when(!has_visible, |d| {
            d.child(
                div()
                    .id("right.empty")
                    .test_support()
                    .aria_label(empty_msg.clone())
                    .text_size(text::small())
                    .text_color(t.muted)
                    .child(empty_msg),
            )
        })
        .children(recent_rows)
        .when(!older_rows.is_empty(), |d| {
            d.child(
                div()
                    .id("right.events.older")
                    .test_support()
                    .pt(space::SM)
                    .child(section_label("Older", cx)),
            )
            .children(older_rows)
        });

    let procs_section = (!procs.is_empty()).then(|| {
        let count = procs.len();
        let rows: Vec<_> = procs
            .into_iter()
            .enumerate()
            .map(|(i, p)| proc_row(i, &p, &scope, window, cx))
            .collect();
        div()
            .id("right.processes")
            .test_support()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .child(section_label(format!("Processes · {count}"), cx))
            .children(rows)
    });

    div()
        .id("right.activity")
        .test_support()
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            if shell::overlay_active(w, cx).as_deref() == Some(popups::event_popover::ID) {
                shell::close_overlay(w, cx);
            }
        })
        .on_scroll(|_, w, cx| {
            if shell::overlay_active(w, cx).as_deref() == Some(popups::event_popover::ID) {
                shell::close_overlay(w, cx);
            }
        })
        .flex()
        .flex_col()
        .size_full()
        .min_h_0()
        .overflow_y_scroll()
        .p(space::LG)
        .gap(space::LG)
        .children(working)
        .child(events)
        .children(procs_section)
        .into_any_element()
}

fn event_tooltip(e: &RailEvent) -> SharedString {
    let primary = match &e.kind {
        RailEventKind::Log(log) if !log.text.trim().is_empty() => util::clip(log.text.trim(), 240),
        _ => e.label.clone(),
    };
    let mut lines = vec![primary];
    match &e.kind {
        RailEventKind::CiFailure(ci) if ci.session_label != ci.repo_name => {
            lines.push(format!("{} · {}", ci.session_label, ci.repo_name));
        }
        RailEventKind::CiFailure(ci) => lines.push(ci.repo_name.clone()),
        RailEventKind::CouncilRun(_) if !e.detail.is_empty() => lines.push(e.detail.clone()),
        RailEventKind::CouncilRun(_) => {}
        RailEventKind::Log(_) => lines.push(e.signal_tip.into()),
    }
    lines.push(e.action_tip.into());
    lines.join("\n").into()
}

#[allow(clippy::too_many_arguments)]
fn event_row(
    i: usize,
    e: &RailEvent,
    active: bool,
    rail_width: Pixels,
    now: i64,
    scope: &ScopeId,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    let (dismiss_focus, dismiss_focused) =
        action_focus(scope.ui_key("right.event.dismiss", &[&e.id]), window, cx);
    let event = e.clone();
    let dismiss_event = e.clone();
    let row_y = Rc::new(Cell::new(None));
    let row_y_click = row_y.clone();
    let signal_tip = e.signal_tip;
    let tip = event_tooltip(e);
    let hover_tip = tip.clone();
    let ground = if active {
        t.active_bg
    } else {
        t.panel_bg.blend(t.hover)
    };

    let age = div()
        .flex_none()
        .whitespace_nowrap()
        .font_family(mono(cx))
        .text_size(text::label())
        .text_color(t.muted)
        .child(util::age(now - e.at));
    let dismiss = ui::icon_button(
        ("right.event.dismiss", i),
        Icon::Close.size(control::SMALL_ICON),
        cx,
    )
    .test_support()
    .track_focus(&dismiss_focus)
    .opacity(0.)
    .group_hover(ui::HOVER, |s| s.opacity(1.))
    .focus(|s| s.opacity(1.))
    .role(Role::Button)
    .aria_label("Dismiss")
    .h_auto()
    .min_w_0()
    .p(space::XS)
    .tooltip(ui::tooltip::for_text("Dismiss event"))
    .on_key_down(stop_activate_key)
    .on_hint_click(move |_, w, cx| {
        data::dismiss_event(&dismiss_event, cx);
        w.refresh();
    });

    div()
        .group(ui::HOVER)
        .flex()
        .items_center()
        .h(rail::row())
        .pr(space::XS)
        .rounded(radius::ITEM)
        .when(active, |r| r.bg(t.active_bg))
        .when(!active, |r| r.hover(|s| s.bg(t.hover)))
        .when(e.read && !active, |r| r.opacity(0.72))
        .child(
            ui::pressable(("right.event", i))
                .test_support()
                .role(Role::Button)
                .aria_label(e.label.clone())
                .aria_description(tip)
                .aria_selected(active)
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(space::SM)
                .pl(space::SM)
                .pr(space::XS)
                .tooltip(ui::tooltip::for_text(hover_tip))
                .on_prepaint(move |bounds, w, cx| {
                    row_y.set(Some(bounds.origin.y));
                    if !active {
                        return;
                    }
                    let vp = w.viewport_size();
                    let rail_strip = rail_width + space::MD * 2.;
                    let at = point(
                        (vp.width - rail_strip - ui::overlay::size::POPOVER).max(space::MD),
                        (bounds.origin.y - space::MD).max(rail::titlebar() + space::MD),
                    );
                    if shell::popover_anchor(popups::event_popover::ID, w, cx)
                        .is_some_and(|cur| cur != (at, rail_strip))
                    {
                        w.defer(cx, move |w, cx| {
                            shell::reposition_overlay(
                                popups::event_popover::ID,
                                at,
                                rail_strip,
                                w,
                                cx,
                            );
                        });
                    }
                })
                .on_hint_click(move |click: &ClickEvent, w, cx| {
                    data::mark_event_read(&event, cx);
                    match &event.kind {
                        RailEventKind::CouncilRun(c) => {
                            shell::close_overlay(w, cx);
                            if Workspace::get(cx).scope().id() == c.scope.id() {
                                shell::enter_session(w, cx);
                                kernel::ui_state::set("council.mode", 2usize, cx);
                                council::show_finding(
                                    &c.repo,
                                    &c.task,
                                    &c.round,
                                    c.first_finding.as_deref(),
                                    cx,
                                );
                            }
                            w.refresh();
                        }
                        RailEventKind::CiFailure(_) | RailEventKind::Log(_) => {
                            let vp = w.viewport_size();
                            let rail_strip = rail_width + space::MD * 2.;
                            let x =
                                (vp.width - rail_strip - ui::overlay::size::POPOVER).max(space::MD);
                            let top = row_y_click.get().unwrap_or(click.position().y);
                            let y = (top - space::MD).max(rail::titlebar() + space::MD);
                            popups::open_event_popover(
                                event.clone(),
                                point(x, y),
                                rail_strip,
                                w,
                                cx,
                            );
                            w.refresh();
                        }
                    }
                })
                .child(
                    div()
                        .id(("right.event.dot", i))
                        .test_support()
                        .aria_label(signal_tip)
                        .flex_none()
                        .tooltip(ui::tooltip::for_text(signal_tip))
                        .child(ui::signal_dot(e.signal, cx)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .text_color(t.fg)
                        .child(e.label.clone()),
                )
                .when(!e.detail.is_empty(), |d| {
                    d.child(
                        div()
                            .flex_none()
                            .max_w(rail::sub_right_max())
                            .truncate()
                            .font_family(mono(cx))
                            .text_size(text::label())
                            .text_color(t.muted)
                            .child(e.detail.clone()),
                    )
                }),
        )
        .child(ui::hover_slot_tabbable(age, dismiss, ground, dismiss_focused).h_full())
        .into_any_element()
}

fn turn_tooltip(turn: &LiveTurn) -> SharedString {
    let mut lines = vec![turn.title.clone()];
    if turn.waiting {
        lines.push("Waiting for you".into());
    }
    if !turn.detail.is_empty() && turn.detail != turn.title {
        lines.push(turn.detail.clone());
    }
    if !turn.meta.is_empty() {
        lines.push(turn.meta.clone());
    }
    if let Some(usage) = turn.resources {
        lines.push(util::format_usage(&usage));
    }
    lines.join("\n").into()
}

fn turn_row(
    i: usize,
    turn: &LiveTurn,
    scope: &ScopeId,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    let key = turn.target.focus_key();
    let (stop_focus, stop_focused) =
        action_focus(scope.ui_key("right.turn.stop", &[&key]), window, cx);
    let stop_target = turn.target.clone();
    let open_target = turn.target.clone();
    let tip = turn_tooltip(turn);
    let hover_tip = tip.clone();
    let ground = t.panel_bg.blend(t.hover);
    let elapsed = div()
        .flex_none()
        .whitespace_nowrap()
        .font_family(mono(cx))
        .text_size(text::label())
        .text_color(t.muted)
        .children(turn.elapsed.clone());
    let stop = ui::quiet_button(("right.stop", i), "Stop", cx)
        .test_support()
        .track_focus(&stop_focus)
        .opacity(0.)
        .group_hover(ui::HOVER, |s| s.opacity(1.))
        .focus(|s| s.opacity(1.))
        .role(Role::Button)
        .aria_label(format!("Stop {}", turn.title))
        .h(segment::height())
        .px(space::SM)
        .on_key_down(stop_activate_key)
        .on_hint_click(move |_, window, cx| stop_target.stop(window, cx));

    div()
        .id(("right.turn", i))
        .test_support()
        .aria_description(tip)
        .group(ui::HOVER)
        .flex()
        .items_center()
        .h(rail::row())
        .pr(space::XS)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .child(
            ui::pressable(("right.turn.open", i))
                .test_support()
                .role(Role::Button)
                .aria_label(turn.title.clone())
                .when(turn.waiting, |d| d.aria_description("Waiting for you"))
                .flex_1()
                .min_w_0()
                .h_full()
                .items_center()
                .gap(space::SM)
                .pl(space::SM)
                .pr(space::XS)
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .tooltip(ui::tooltip::for_text(hover_tip))
                .on_hint_click(move |_, w, cx| open_target.open(w, cx))
                .child(ui::signal_dot(
                    if turn.waiting {
                        Signal::Wait
                    } else {
                        Signal::Pulse
                    },
                    cx,
                ))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .child(turn.title.clone()),
                ),
        )
        .child(ui::hover_slot_tabbable(elapsed, stop, ground, stop_focused).h_full())
        .into_any_element()
}

fn proc_row(
    i: usize,
    p: &Entity<proc::Proc>,
    scope: &ScopeId,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let t = theme(cx);
    let pr = p.read(cx);
    let (repo, name) = (pr.repo.clone(), pr.name.clone());
    let repo_name = Workspace::get(cx).name_of(&repo).to_string();
    let (signal, state_text, state_detail) = match &pr.state {
        ProcState::Running => {
            let s = if pr.ready { "ready" } else { "running" };
            let detail = pr
                .ready_line
                .as_deref()
                .map(str::trim)
                .filter(|l| !l.is_empty())
                .map_or_else(|| s.into(), |l| format!("{s} · {}", util::clip(l, 96)));
            (Signal::Ready, s, detail)
        }
        ProcState::Starting => (Signal::Pulse, "starting", "starting".into()),
        ProcState::Failed(err) => (
            Signal::Fail,
            "failed",
            if err.trim().is_empty() {
                "failed".into()
            } else {
                format!("failed · {}", util::clip(err.trim(), 96))
            },
        ),
        ProcState::Exited(Some(0)) | ProcState::Stopped => {
            (Signal::Neutral, "stopped", "stopped".into())
        }
        ProcState::Exited(Some(code)) => (Signal::Fail, "exited", format!("exited ({code})")),
        ProcState::Exited(None) => (Signal::Fail, "exited", "exited".into()),
    };
    let proc_focus = window
        .use_keyed_state(
            SharedString::from(scope.ui_key("right.proc", &[&repo, &name])),
            cx,
            |_, cx| cx.focus_handle().tab_index(0).tab_stop(true),
        )
        .read(cx)
        .clone();
    let tip: SharedString =
        format!("{name}\n{repo_name} · {state_detail}\nClick to open log").into();
    let hover_tip = tip.clone();
    let log_name = name.clone();
    ui::pressable(("right.proc", i))
        .test_support()
        .track_focus(&proc_focus)
        .tab_index(0)
        .role(Role::Button)
        .aria_label(name.clone())
        .aria_description(tip)
        .h(rail::row())
        .w_full()
        .min_w_0()
        .px(space::SM)
        .gap(space::SM)
        .rounded(radius::ITEM)
        .hover(|s| s.bg(t.hover))
        .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        .on_key_down(stop_activate_key)
        .tooltip(ui::tooltip::for_text(hover_tip))
        .on_hint_click(move |_, w, cx| {
            shell::enter_session(w, cx);
            processes::show_run(repo.clone(), log_name.clone(), w, cx);
        })
        .child(ui::signal_dot(signal, cx))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .text_size(text::small())
                .font_weight(FontWeight::MEDIUM)
                .text_color(t.fg)
                .child(name),
        )
        .child(
            div()
                .flex()
                .flex_none()
                .items_center()
                .gap(space::XS)
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.muted)
                .child(
                    div()
                        .min_w_0()
                        .max_w(rail::sub_right_max())
                        .truncate()
                        .child(repo_name),
                )
                .child(
                    div()
                        .flex_none()
                        .whitespace_nowrap()
                        .child(format!("· {state_text}").test_text(format!("· {state_text}"))),
                ),
        )
        .into_any_element()
}
