//! The Stillness left rail (full and slim) and right rail (Working now, Events, Processes).

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use detached_core::adapters::{ANTIGRAVITY, CLAUDE, CODEX};
use detached_core::limits::Snapshot;
use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::sessions::{MAIN, MemberState, Stage, Workset};
use detached_core::types::{InProgress, RepoStatus};
use gpui_kit::base::{ElementExt, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, AnyView, App, ClickEvent, Div, ElementId, Entity, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, MouseButton, ParentElement, Pixels, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div, point, prelude::FluentBuilder,
    transparent_black,
};
use kernel::calls::ScopeId;
use kernel::doc::Doc;
use kernel::proc::{self, State as ProcState};
use kernel::repo::Repo;
use kernel::waiting::Entry;
use kernel::workspace::Workspace;

use super::data::{self, LiveTurn, RailEvent, RailEventKind, RailEvents};
use super::overview::OverviewState;
use super::{ShellView, Side};
use crate::{
    actions, chat, council, dock, files, keymap, processes, sessions, settings, util, waiting,
};
use ui::key_hints::HintClick;
use ui::menu::ContextMenu;
use ui::theme::{control, mono, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(super) struct SessionFocus {
    pub row: FocusHandle,
    pub rename: FocusHandle,
    pub chat: FocusHandle,
    pub action_focused: bool,
}

pub(super) struct LeftData<'a> {
    pub view: ShellView,
    pub explorer_open: bool,
    pub narrow: bool,
    pub waiting_count: usize,
    pub waiting: &'a [Entry],
    pub attention: &'a [sessions::attention::MissionAttention],
    pub overview: &'a Entity<OverviewState>,
    pub row_focus: &'a HashMap<String, SessionFocus>,
    pub keyboard_row: Option<&'a str>,
    pub ready_count: usize,
    pub plugins: &'a [Plugin],
    pub quota: Option<&'a Snapshot>,
}

pub(super) fn full_left(d: LeftData<'_>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let w = Workspace::get(cx);
    let new = (d.view == ShellView::Session)
        .then(|| sessions::provision::new_page(cx))
        .flatten();
    let saved = new.as_ref().and_then(|(_, id)| id.as_deref());
    let browsing = d.view == ShellView::Session && new.is_none();
    let in_overview = d.view == ShellView::Overview;
    let archived = browsing && w.shown() == Some(&Doc::SessionArchive);
    let repos_active =
        browsing && matches!(w.shown(), Some(Doc::Tool { name, .. }) if name == "repos");
    let selected_session = if browsing && !archived {
        Some(w.session_id())
    } else {
        saved
    };
    let selected_chat = (browsing && !w.session_tab_only())
        .then(|| w.shown())
        .flatten();
    let provisional = new.as_ref().filter(|_| {
        !w.sessions()
            .iter()
            .any(|s| s.visible() && saved == Some(s.id.as_str()))
    });

    let fold = ui::titled_action(
        ui::icon_button("sessions.fold", Icon::PanelLeft.size(rail::ICON), cx),
        "Hide sessions",
        "panel.sessions",
    )
    .test_support()
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.sessions"));

    let (main_repos, worktrees) = util::repo_counts(w.repos());
    let repos_detail = (worktrees > 0).then(|| {
        format!(
            "{} · {}",
            util::count_label(main_repos, "repo", "repos"),
            util::count_label(worktrees, "worktree", "worktrees"),
        )
    });

    let nav = div()
        .flex()
        .flex_col()
        .flex_none()
        .gap(space::XXS)
        .child(
            div()
                .flex()
                .items_center()
                .gap(space::XXS)
                .child(div().flex_1().min_w_0().child(nav_item(
                    "rail.overview",
                    Icon::Overview,
                    "Overview",
                    in_overview,
                    (d.waiting_count > 0).then_some((d.waiting_count, Some(Signal::Wait))),
                    |_, w, cx| actions::dispatch(w, cx, "panel.overview"),
                    cx,
                )))
                .child(explorer_fold_button("rail.files", d.explorer_open, cx))
                .child(fold),
        )
        .child(nav_item(
            "rail.review",
            Icon::Check,
            "Review",
            d.view == ShellView::Review,
            (d.ready_count > 0).then_some((d.ready_count, Some(Signal::Ready))),
            |_, w, cx| actions::dispatch(w, cx, "panel.review"),
            cx,
        ))
        .child(
            nav_item(
                "rail.repos",
                Icon::Repo,
                "Repositories",
                repos_active,
                (main_repos > 0).then_some((main_repos, None)),
                |_, w, cx| actions::dispatch(w, cx, "panel.repositories"),
                cx,
            )
            .when_some(repos_detail, |d, tip| {
                let tip = SharedString::from(tip);
                d.aria_description(tip.clone())
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
            }),
        );

    let add_session = ui::titled_action(
        ui::icon_button(
            "sessions.new",
            Icon::Plus.size(theme::control::SMALL_ICON),
            cx,
        ),
        "New session",
        "session.new",
    )
    .test_support()
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.new"));

    let sessions_head = div()
        .flex()
        .items_center()
        .justify_between()
        .px(space::MD)
        .child(section_label("Sessions", cx))
        .child(add_session);

    let expanded = sessions::expanded(cx);
    let mut focused_summary: Option<(String, Vec<String>)> = None;
    let main_row = session_row(
        None,
        selected_session,
        selected_chat,
        &expanded,
        &d,
        &mut focused_summary,
        cx,
    );
    let other_rows: Vec<_> = w
        .sessions()
        .iter()
        .filter(|s| s.visible())
        .map(|set| {
            session_row(
                Some(set),
                selected_session,
                selected_chat,
                &expanded,
                &d,
                &mut focused_summary,
                cx,
            )
        })
        .collect();
    let sessions_rows = div()
        .id("sessions.rows")
        .test_support()
        .role(Role::List)
        .aria_label("Sessions")
        .flex()
        .flex_col()
        .gap(space::XXS)
        .child(main_row)
        .when_some(provisional, |list, (name, _)| {
            list.child(
                div()
                    .id("sessions.provisional")
                    .test_support()
                    .role(Role::ListItem)
                    .aria_label(name.clone())
                    .aria_selected(true)
                    .flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .px(space::MD)
                    .py(space::SM)
                    .rounded(radius::ITEM)
                    .bg(t.active_bg)
                    .shadow(vec![ui::marker(cx)])
                    .text_size(text::body())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().min_w_0().truncate().child(name.clone())),
            )
        })
        .children(other_rows);

    let enabled_plugins: Vec<_> = d
        .plugins
        .iter()
        .filter(|p| p.state == PluginState::On && !p.shadowed && !p.manifest.tabs.is_empty())
        .collect();
    let plugins_section = (!enabled_plugins.is_empty()).then(|| {
        div()
            .id("rail.plugins")
            .test_support()
            .flex()
            .flex_col()
            .w_full()
            .min_w_0()
            .gap(space::XXS)
            .child(
                div()
                    .px(space::MD)
                    .py(space::XXS)
                    .child(section_label("Plugins", cx)),
            )
            .children(enabled_plugins.into_iter().map(|p| plugin_row(p, cx)))
            .child(
                ui::pressable_shrink("rail.plugins.manage")
                    .test_support()
                    .role(Role::Button)
                    .aria_label("Manage plugins")
                    .w_full()
                    .h(rail::row())
                    .px(space::MD)
                    .gap(space::MD)
                    .rounded(radius::ITEM)
                    .text_size(text::body())
                    .text_color(t.muted)
                    .hover(|s| s.bg(t.hover).text_color(t.fg))
                    .on_hint_click(|_, _, cx| settings::open(cx, "plugins"))
                    .child(Icon::Gear.size(control::ICON))
                    .child(div().flex_1().min_w_0().truncate().child("Manage plugins…")),
            )
    });

    let middle = div()
        .id("rail.scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap(space::LG)
        .when(
            in_overview && d.waiting_count > 0 && waiting::has_remote(cx),
            |d_middle| {
                let selected = &d.overview.read(cx).machine_filter;
                d_middle.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(space::XXS)
                        .child(
                            div()
                                .px(space::MD)
                                .child(section_label("Filter by machine", cx)),
                        )
                        .children(
                            waiting::machine_filters(d.waiting, cx)
                                .into_iter()
                                .enumerate()
                                .map(|(i, row)| {
                                    let count = row.count
                                        + d.attention
                                            .iter()
                                            .filter(|r| {
                                                row.machine
                                                    .as_ref()
                                                    .is_none_or(|m| *m == r.scope.machine)
                                            })
                                            .count();
                                    let active = selected == &row.machine;
                                    let state = d.overview.clone();
                                    ui::pressable(("needs.filter", i))
                                        .test_support()
                                        .role(Role::Button)
                                        .aria_label(row.label.clone())
                                        .aria_selected(active)
                                        .h(rail::row())
                                        .px(space::MD)
                                        .gap(space::SM)
                                        .rounded(radius::ITEM)
                                        .text_size(text::small())
                                        .hover(|s| s.bg(t.hover))
                                        .when(active, |s| {
                                            s.bg(t.active_bg).shadow(vec![ui::marker(cx)])
                                        })
                                        .children(row.signal.map(|s| ui::signal_dot(s, cx)))
                                        .child(div().flex_1().min_w_0().truncate().child(row.label))
                                        .child(div().text_color(t.muted).child(count.to_string()))
                                        .on_hint_click(move |_, _, cx| {
                                            state.update(cx, |s, cx| {
                                                s.machine_filter = row.machine.clone();
                                                cx.notify();
                                            });
                                        })
                                }),
                        ),
                )
            },
        )
        .child(
            div()
                .flex()
                .flex_col()
                .gap(space::XS)
                .child(sessions_head)
                .child(sessions_rows),
        )
        .children(plugins_section);

    let archive_count = dock::archived_tabs(cx).len()
        + w.sessions().iter().filter(|s| s.archived.is_some()).count();
    let archive_label = if archive_count > 0 {
        format!("Archive · {archive_count}")
    } else {
        "Archive".into()
    };
    let archive_tip = SharedString::from(archive_label.clone());
    let archive_btn = ui::pressable_shrink("sessions.archive")
        .test_support()
        .role(Role::Button)
        .aria_label("Archive")
        .aria_description(format!("{archive_count} archived"))
        .aria_selected(archived)
        .aria_toggled(archived.into())
        .tooltip(move |window, cx| Tooltip::new(archive_tip.clone()).build(window, cx))
        .h(segment::height())
        .px(space::MD)
        .rounded(radius::ITEM)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if archived { t.fg } else { t.muted })
        .when(archived, |b| b.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .when(!archived, |b| b.hover(|s| s.bg(t.hover).text_color(t.fg)))
        .on_hint_click(|_, w, cx| {
            super::enter_session(w, cx);
            crate::sessions::provision::dismiss_new(cx);
            crate::sessions::open_archive(w, cx);
        })
        .child(div().min_w_0().truncate().child(archive_label))
        .relative()
        .child(ui::anchor("sessions.archive"));

    let settings_chord = keymap::chord_for("app.settings", cx);
    let settings_btn = ui::pressable("rail.settings")
        .test_support()
        .role(Role::Button)
        .aria_label("Settings")
        .h(segment::height())
        .px(space::MD)
        .gap(space::XS)
        .rounded(radius::ITEM)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .whitespace_nowrap()
        .text_color(t.muted)
        .hover(|s| s.bg(t.hover).text_color(t.fg))
        .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "app.settings"))
        .child("Settings")
        .when(!d.narrow && !settings_chord.is_empty(), |b| {
            b.child(ui::kbd(settings_chord, cx))
        })
        .child(ui::anchor("rail.settings"));

    let quota_rows: Vec<_> = d
        .quota
        .into_iter()
        .flat_map(|snapshot| {
            [&CLAUDE, &ANTIGRAVITY, &CODEX]
                .into_iter()
                .filter(|provider| {
                    kernel::session::limits::supported(
                        provider,
                        Workspace::get(cx).scope().id(),
                        cx,
                    )
                })
                .filter_map(|provider| {
                    ui::quota_summary(provider, snapshot.current(provider.id), cx).map(|row| {
                        row.role(Role::Button)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.usage"))
                    })
                })
        })
        .collect();
    let quota = (!quota_rows.is_empty())
        .then(|| div().flex().flex_col().gap(space::XXS).children(quota_rows));
    let keyboard_summary = focused_summary.map(|(id, lines)| {
        div()
            .id(SharedString::from(format!("sessions.row.{id}.summary")))
            .test_support()
            .aria_label(lines.join("\n"))
            .flex()
            .flex_col()
            .flex_none()
            .w_full()
            .min_w_0()
            .overflow_hidden()
            .text_size(text::label())
            .text_color(t.muted)
            .children(
                lines
                    .into_iter()
                    .map(|line| div().w_full().min_w_0().truncate().child(line)),
            )
    });
    let footer = div()
        .flex()
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .justify_between()
        .gap(space::XS)
        .pt(space::SM)
        .when(quota.is_some() || keyboard_summary.is_some(), |f| {
            f.border_t_1().border_color(t.line)
        })
        .child(archive_btn)
        .child(settings_btn);

    let bottom = div()
        .id("rail.quota")
        .test_support()
        .relative()
        .flex()
        .flex_col()
        .flex_none()
        .gap(space::SM)
        .pt(space::SM)
        .border_t_1()
        .border_color(t.line)
        .children(keyboard_summary)
        .children(quota)
        .child(footer)
        .child(ui::anchor("rail.quota"));

    div()
        .id("sessions")
        .test_support()
        .size_full()
        .min_h_0()
        .child(
            ui::panel(div(), cx)
                .flex()
                .flex_col()
                .size_full()
                .min_h_0()
                .overflow_hidden()
                .p(space::MD)
                .gap(space::LG)
                .child(nav)
                .child(middle)
                .child(bottom),
        )
        .into_any_element()
}

fn initials(names: &[&str], at: usize, seen: &mut std::collections::HashSet<String>) -> String {
    let name = names[at];
    let first = name.chars().next().unwrap_or('?');
    let shared = names
        .iter()
        .enumerate()
        .filter(|&(i, other)| i != at && other.starts_with(first));
    let mut label = first.to_string();
    if shared.clone().next().is_some() {
        let prefix = shared
            .map(|(_, other)| {
                name.chars()
                    .zip(other.chars())
                    .take_while(|(a, b)| a == b)
                    .count()
            })
            .max()
            .unwrap_or(1);
        if let Some(suffix) = name.chars().nth(prefix) {
            label.push(suffix);
        }
    }
    if seen.insert(label.clone()) {
        return label;
    }
    (2..)
        .map(|i| format!("{first}{i}"))
        .find(|candidate| seen.insert(candidate.clone()))
        .unwrap_or(label)
}

pub(super) fn slim_left(
    view: ShellView,
    waiting_count: usize,
    ready_count: usize,
    explorer_folded: bool,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let w = Workspace::get(cx);
    let in_overview = view == ShellView::Overview;
    let new = (view == ShellView::Session)
        .then(|| sessions::provision::new_page(cx))
        .flatten();
    let browsing = view == ShellView::Session && new.is_none();
    let archived = browsing && w.shown() == Some(&Doc::SessionArchive);
    let repos_active =
        browsing && matches!(w.shown(), Some(Doc::Tool { name, .. }) if name == "repos");
    let selected_session = if browsing && !archived {
        Some(w.session_id())
    } else {
        new.as_ref().and_then(|(_, id)| id.as_deref())
    };
    let archive_count = dock::archived_tabs(cx).len()
        + w.sessions().iter().filter(|s| s.archived.is_some()).count();

    let fold = ui::titled_action(
        ui::icon_button("sessions.fold", Icon::PanelLeft.size(rail::ICON), cx),
        "Show sessions",
        "panel.sessions",
    )
    .test_support()
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.sessions"));

    let overview = slim_button(
        "rail.overview",
        Icon::Overview,
        "Overview",
        Some("panel.overview"),
        in_overview,
        (waiting_count > 0).then_some(Signal::Wait),
        cx,
    )
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.overview"));

    let review = slim_button(
        "rail.review",
        Icon::Check,
        "Review",
        Some("panel.review"),
        view == ShellView::Review,
        (ready_count > 0).then_some(Signal::Ready),
        cx,
    )
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.review"));

    let repos = slim_button(
        "rail.repos",
        Icon::Repo,
        "Repositories",
        Some("panel.repositories"),
        repos_active,
        None,
        cx,
    )
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.repositories"));

    let explorer = explorer_folded.then(|| explorer_fold_button("explorer.fold", false, cx));
    let sets = w.sessions().iter().filter(|s| s.visible());
    let labels: Vec<_> = sets.clone().map(|s| s.name.trim()).collect();
    let mut seen = std::collections::HashSet::new();
    let mut at = 0;
    let session_buttons = std::iter::once(None).chain(sets.map(Some)).map(|set| {
        let (id, name) = set.map_or((MAIN, "Main checkouts"), |s| (&s.id, &s.name));
        let active = selected_session == Some(id);
        let signal = data::session_signal(cx, set).signal;
        let signal = (signal != Signal::Neutral).then_some(signal);
        let face = match set {
            Some(_) => {
                let label = initials(&labels, at, &mut seen);
                at += 1;
                div()
                    .text_size(text::small())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(label)
                    .into_any_element()
            }
            None => Icon::Home.size(rail::ICON).into_any_element(),
        };
        let id = id.to_string();
        ui::titled(
            ui::icon_button(SharedString::from(format!("rail.session.{id}")), face, cx),
            name.to_string(),
        )
        .relative()
        .flex_none()
        .size(rail::SLIM_ICON)
        .test_support()
        .aria_selected(active)
        .tab_index(0)
        .when(active, |b| {
            b.bg(t.active_bg)
                .text_color(t.fg)
                .shadow(vec![ui::marker(cx)])
        })
        .when_some(signal, |b, sig| b.child(pip(sig, cx)))
        .when(set.is_none(), |b| b.child(ui::anchor("sessions.row.main")))
        .on_hint_click(move |_, w, cx| sessions::select_from_rail(&id, w, cx))
    });

    let add_session = ui::titled_action(
        ui::icon_button("sessions.new", Icon::Plus.size(rail::ICON), cx),
        "New session",
        "session.new",
    )
    .test_support()
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "session.new"));

    let archive = ui::icon_button("sessions.archive", Icon::Archive.size(rail::ICON), cx)
        .test_support()
        .role(Role::Button)
        .aria_label("Archive")
        .aria_description(format!("{archive_count} archived"))
        .aria_selected(archived)
        .aria_toggled(archived.into())
        .tooltip(move |window, cx| {
            Tooltip::new(format!("Archive ({archive_count})")).build(window, cx)
        })
        .when(archived, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .relative()
        .child(ui::anchor("sessions.archive"))
        .on_hint_click(|_, w, cx| {
            super::enter_session(w, cx);
            crate::sessions::provision::dismiss_new(cx);
            crate::sessions::open_archive(w, cx);
        });

    let settings = ui::titled_action(
        ui::icon_button("rail.settings", Icon::Gear.size(rail::ICON), cx),
        "Settings",
        "app.settings",
    )
    .test_support()
    .child(ui::anchor("rail.settings"))
    .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "app.settings"));

    ui::panel(div(), cx)
        .id("shell.rail")
        .test_support()
        .w(rail::WIDTH)
        .h_full()
        .flex_none()
        .flex()
        .flex_col()
        .items_center()
        .overflow_hidden()
        .py(space::MD)
        .gap(space::SM)
        .child(fold)
        .child(overview)
        .child(review)
        .child(repos)
        .children(explorer)
        .child(
            div()
                .id("rail.sessions")
                .test_support()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .items_center()
                .gap(space::SM)
                .overflow_y_scroll()
                .children(session_buttons),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_none()
                .items_center()
                .gap(space::SM)
                .pt(space::XS)
                .border_t_1()
                .border_color(t.line)
                .child(add_session)
                .child(archive)
                .child(settings),
        )
        .into_any_element()
}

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

pub(super) fn right_rail(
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
                    .tooltip(|w, cx| Tooltip::new("Dismiss all read events").build(w, cx))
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
                    .tooltip(move |w, cx| Tooltip::new(all_tip.clone()).build(w, cx))
                    .on_hint_click(move |_, w, cx| {
                        if has_older {
                            super::toggle_all_events(w, cx);
                        } else {
                            super::enter_session(w, cx);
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

    ui::panel(div(), cx)
        .id("shell.right")
        .test_support()
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            if super::overlay_active(w, cx).as_deref() == Some(super::popups::event_popover::ID) {
                super::close_overlay(w, cx);
            }
        })
        .on_scroll(|_, w, cx| {
            if super::overlay_active(w, cx).as_deref() == Some(super::popups::event_popover::ID) {
                super::close_overlay(w, cx);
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

fn tip_tooltip(tip: SharedString, window: &mut Window, cx: &mut App) -> AnyView {
    Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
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
    .tooltip(|w, cx| Tooltip::new("Dismiss event").build(w, cx))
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
        .when(active, |r| r.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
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
                .tooltip(move |w, cx| tip_tooltip(hover_tip.clone(), w, cx))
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
                    if super::popover_anchor(super::popups::event_popover::ID, w, cx)
                        .is_some_and(|cur| cur != (at, rail_strip))
                    {
                        w.defer(cx, move |w, cx| {
                            super::reposition_overlay(
                                super::popups::event_popover::ID,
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
                            super::close_overlay(w, cx);
                            if Workspace::get(cx).scope().id() == c.scope.id() {
                                super::enter_session(w, cx);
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
                            super::popups::open_event_popover(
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
                        .tooltip(move |w, cx| Tooltip::new(signal_tip).build(w, cx))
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
        lines.push(ui::agent_resources_label(usage));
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
                .tooltip(move |w, cx| tip_tooltip(hover_tip.clone(), w, cx))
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
        .tooltip(move |w, cx| tip_tooltip(hover_tip.clone(), w, cx))
        .on_hint_click(move |_, w, cx| {
            super::enter_session(w, cx);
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

fn nav_item(
    id: &'static str,
    icon: Icon,
    label: &'static str,
    active: bool,
    count: Option<(usize, Option<Signal>)>,
    on_click: impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let t = theme(cx);
    ui::pressable(id)
        .test_support()
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(active)
        .h(rail::row())
        .w_full()
        .px(space::MD)
        .gap(space::MD)
        .rounded(radius::ITEM)
        .text_size(text::body())
        .font_weight(if active {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .text_color(if active { t.fg } else { t.muted })
        .when(active, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
        .when(!active, |d| d.hover(|s| s.bg(t.hover).text_color(t.fg)))
        .on_hint_click(on_click)
        .child(ui::anchor(id))
        .child(icon.size(control::ICON))
        .child(div().flex_1().min_w_0().truncate().child(label))
        .when_some(count, |d, (n, sig)| {
            let color = match sig {
                Some(Signal::Wait) => t.wait,
                Some(Signal::Ready) => t.ready,
                Some(Signal::Fail) => t.fail,
                _ => t.muted,
            };
            d.child(
                div()
                    .id(SharedString::from(format!("{id}.count")))
                    .test_support()
                    .aria_label(n.to_string())
                    .flex_none()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .when(sig.is_some(), |c| c.font_weight(FontWeight::SEMIBOLD))
                    .text_color(color)
                    .child(n.to_string()),
            )
        })
}

fn slim_button(
    id: &'static str,
    icon: Icon,
    title: &'static str,
    action: Option<&'static str>,
    active: bool,
    pip: Option<Signal>,
    cx: &App,
) -> gpui_kit::base::ObservedElement<gpui_kit::Stateful<Div>> {
    let t = theme(cx);
    let base = ui::icon_button(id, icon.size(rail::ICON), cx)
        .relative()
        .size(rail::SLIM_ICON)
        .when(active, |b| {
            b.bg(t.active_bg)
                .text_color(t.fg)
                .shadow(vec![ui::marker(cx)])
        })
        .when_some(pip, |b, sig| b.child(self::pip(sig, cx)))
        .child(ui::anchor(id));
    let b = match action {
        Some(a) => ui::titled_action(base, title, a),
        None => ui::titled(base, title),
    };
    b.test_support().aria_selected(active)
}

fn pip(signal: Signal, cx: &App) -> Div {
    div()
        .absolute()
        .top(space::XS)
        .right(space::XS)
        .child(ui::signal_dot(signal, cx))
}

fn explorer_fold_button(id: &'static str, shown: bool, cx: &App) -> AnyElement {
    let (icon, title, action) = match (files::explorer_mode(cx), shown) {
        (files::ExplorerMode::Files, false) => (Icon::Folder, "Show files", Some("panel.project")),
        (files::ExplorerMode::Files, true) => (Icon::Folder, "Hide files", Some("panel.project")),
        (files::ExplorerMode::Changes, false) => (Icon::Changes, "Show changes", None),
        (files::ExplorerMode::Changes, true) => (Icon::Changes, "Hide changes", None),
    };
    let base = ui::icon_button(id, icon.size(rail::ICON), cx);
    let button = match action {
        Some(a) => ui::titled_action(base, title, a),
        None => ui::titled(base, title),
    }
    .aria_expanded(shown)
    .aria_toggled(shown.into());
    button
        .test_support()
        .child(ui::anchor("rail.files"))
        .on_hint_click(|_, w, cx| {
            let in_session =
                super::shell(w, cx).is_some_and(|s| s.read(cx).view == ShellView::Session);
            let shown = in_session && super::side_open(Side::Explorer, w, cx);
            super::enter_session(w, cx);
            super::set_side(Side::Explorer, !shown, w, cx);
        })
        .into_any_element()
}

fn plugin_row(plugin: &Plugin, cx: &App) -> AnyElement {
    let t = theme(cx);
    let m = &plugin.manifest;
    div()
        .flex()
        .flex_col()
        .w_full()
        .min_w_0()
        .gap(space::XXS)
        .child(
            div()
                .flex()
                .w_full()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .px(space::MD)
                .text_color(t.muted)
                .child(Icon::Plugin.size(control::ICON))
                .child(div().flex_1().min_w_0().truncate().child(m.name.clone())),
        )
        .children(m.tabs.iter().map(|tab| {
            let id = format!("plugin.{}.{}", m.id, tab.id);
            ui::pressable_shrink(SharedString::from(format!("rail.{id}")))
                .test_support()
                .role(Role::Button)
                .aria_label(tab.title.clone())
                .w_full()
                .h(rail::row())
                .px(space::LG)
                .rounded(radius::ITEM)
                .text_size(text::body())
                .text_color(t.muted)
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .on_hint_click(move |_, w, cx| actions::dispatch(w, cx, &id))
                .child(div().flex_1().min_w_0().truncate().child(tab.title.clone()))
        }))
        .into_any_element()
}

fn session_row(
    set: Option<&Workset>,
    selected_session: Option<&str>,
    selected_chat: Option<&Doc>,
    expanded_ids: &[String],
    d: &LeftData<'_>,
    focused_summary: &mut Option<(String, Vec<String>)>,
    cx: &App,
) -> AnyElement {
    let w = Workspace::get(cx);
    let t = theme(cx);
    let (id, name) = set.map_or((MAIN, "Main checkouts"), |set| {
        (set.id.as_str(), set.name.as_str())
    });
    let narrow = d.narrow;
    let focus = &d.row_focus[id];
    let keyboard_focused = d.keyboard_row == Some(id);
    let scope = w.scope().id();
    let mut chats = chat::chats_of(scope, id, cx);
    let reports = chat::worker_reports(scope, &chats, cx);
    chats.retain(|c| {
        c.worker.is_none()
            && !reports.contains_key(&c.key(cx))
            && (c.conductor || !c.tab.chat.as_ref().is_some_and(|m| m.read(cx).is_new(cx)))
    });
    let meta = data::session_signal(cx, set);
    let badge = [
        chat::State::Waiting,
        chat::State::Failed,
        chat::State::Working,
        chat::State::Done,
    ]
    .into_iter()
    .find(|state| chats.iter().any(|c| c.state(cx) == *state));
    let expanded = expanded_ids.iter().any(|open| open == id);
    let active_chat = |c: &chat::SessionChat| {
        selected_session == Some(id)
            && !c.past_only
            && matches!(selected_chat, Some(Doc::Chat { repo, n }) if repo == &c.tab.repo && *n == c.tab.n)
    };
    let selected = selected_session == Some(id) && !(expanded && chats.iter().any(active_chat));
    let earlier = chats.iter().filter(|c| c.past_only && !c.conductor).count();
    let has_chats = !chats.is_empty();
    let chat_rows = chats
        .into_iter()
        .filter(|c| !c.past_only || c.conductor)
        .map(|c| {
            let active = active_chat(&c);
            let state = c.state(cx);
            let title = c.title(cx);
            let row_id = if c.past_only {
                format!("sessions.chat.{id}.{}", c.key(cx))
            } else {
                format!("sessions.chat.{id}.{}.{}", c.tab.repo, c.tab.n)
            };
            let desc = if c.conductor {
                format!("Conductor · {state:?} · {}", c.tab.place)
            } else {
                format!("{state:?} · {}", c.tab.place)
            };
            let tip = if c.conductor {
                format!("Conductor · {title}\n{state:?} · {}", c.tab.place)
            } else {
                format!("{title}\n{state:?} · {}", c.tab.place)
            };
            let conductor_icon = c.conductor.then(|| {
                div()
                    .id(SharedString::from(format!("{row_id}.conductor")))
                    .test_support()
                    .aria_label("Conductor")
                    .flex_none()
                    .text_color(t.muted)
                    .child(Icon::Conductor.size(control::SMALL_ICON))
            });
            let context = c.clone();
            ui::pressable(SharedString::from(row_id))
                .test_support()
                .tab_index(0)
                .role(Role::ListItem)
                .aria_label(title.clone())
                .aria_description(desc)
                .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                .aria_selected(active)
                .gap(space::SM)
                .pl(space::XL)
                .pr(space::MD)
                .py(space::XS)
                .rounded(radius::ITEM)
                .text_size(text::small())
                .when(active, |d| d.bg(t.active_bg).shadow(vec![ui::marker(cx)]))
                .hover(|d| d.bg(t.hover))
                .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
                .child(chat::state_icon(state, cx))
                .children(conductor_icon)
                .child(div().min_w_0().truncate().child(title))
                .on_context_menu(move |cx| context.menu(cx))
                .on_hint_click(move |_, w, cx| {
                    super::enter_session(w, cx);
                    c.open(cx);
                })
                .into_any_element()
        });

    let status = |path: &str| Repo::get(cx, path).and_then(Repo::status);
    let needs_look = |path: &str, state: MemberState| {
        state != MemberState::Ready || status(path).is_some_and(|s| s.in_progress.is_some())
    };
    let branch = set.and_then(sessions::shared_branch);
    let members: Vec<_> = if expanded {
        if let Some(set) = set {
            set.members
                .iter()
                .filter(|m| needs_look(&m.path, m.state))
                .map(|m| {
                    let info = w.name_of(&m.repo);
                    let mname = if info == m.repo {
                        util::folder_name(info)
                    } else {
                        info
                    };
                    member_row(
                        mname.to_owned(),
                        &m.path,
                        m.state,
                        Some((id, &m.repo)),
                        branch,
                        cx,
                    )
                })
                .collect()
        } else {
            w.repos()
                .iter()
                .filter(|r| r.worktree_of.is_none())
                .filter(|r| needs_look(&r.path, MemberState::Ready))
                .map(|r| member_row(r.name.clone(), &r.path, MemberState::Ready, None, None, cx))
                .collect()
        }
    } else {
        vec![]
    };

    let id = id.to_string();
    let history_id = id.clone();
    let new_id = id.clone();
    let repo_id = id.clone();
    let has_repos = set.map_or_else(
        || w.repos().iter().any(|r| r.worktree_of.is_none()),
        |s| s.members.iter().any(|m| m.state.usable()),
    );
    let new_chat = move |window: &mut Window, cx: &mut App| {
        sessions::select(&new_id, window, cx);
        if Workspace::get(cx).session_id() == new_id {
            chat::new_session_chat(cx);
        }
    };
    let menu_chat = new_chat.clone();
    let menu_repo_chat = move |window: &mut Window, cx: &mut App| {
        sessions::select(&repo_id, window, cx);
        if Workspace::get(cx).session_id() == repo_id {
            chat::choose_repo_chat(window, cx);
        }
    };
    let hover_button = |button_id: String, icon: Icon, title: String, handle: &FocusHandle| {
        ui::titled(
            ui::icon_button(
                SharedString::from(button_id),
                icon.size(control::SMALL_ICON),
                cx,
            )
            .h_auto()
            .min_w_0()
            .p(space::XS),
            title,
        )
        .test_support()
        .track_focus(handle)
        .opacity(0.)
        .group_hover(ui::HOVER, |s| s.opacity(1.))
        .focus(|s| s.opacity(1.))
        .on_key_down(|e, _, cx| {
            // Overview handles the same keys while the button waits for key-up.
            if !e.keystroke.modifiers.modified()
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
            }
        })
    };
    let chat_button = hover_button(
        format!("sessions.newChat.{id}"),
        Icon::Chat,
        format!("New chat in {name}"),
        &focus.chat,
    )
    .on_hint_click(move |_, window, cx| {
        cx.stop_propagation();
        new_chat(window, cx);
    });
    let label_id = id.clone();
    let toggle_id = id.clone();
    let action_id = id.clone();
    let editable = set.is_some();
    let rename = move |window: &mut Window, cx: &mut App| {
        sessions::select(&action_id, window, cx);
        actions::dispatch(window, cx, "session.rename");
    };
    let context = rename.clone();
    let rename_button = editable.then(|| {
        hover_button(
            format!("sessions.rename.{id}"),
            Icon::Edit,
            "Rename session".into(),
            &focus.rename,
        )
        .on_hint_click(move |_, window, cx| {
            rename(window, cx);
            cx.stop_propagation();
        })
    });
    let operations = set.cloned();
    let title = name.to_string();

    let badge_el = badge.map(|state| {
        div()
            .id(SharedString::from(format!("sessions.row.{id}.state")))
            .test_support()
            .aria_label(SharedString::from(format!("{state:?}")))
            .child(chat::state_icon(state, cx))
    });

    let tasks = set.and_then(|set| kernel::workset::tasks::progress(cx, &set.id));
    let task_summary = tasks.map(|(done, total)| format!("Tasks: {done} of {total} complete"));
    let summary = [
        task_summary.clone(),
        badge.map(|state| format!("Chat: {state:?}")),
        Some(format!("Repository: {}", meta.repository_detail)),
    ]
    .into_iter()
    .flatten()
    .collect::<Vec<_>>();
    let detail = summary.join("\n");
    if narrow && keyboard_focused {
        *focused_summary = Some((label_id.clone(), summary));
    }
    let row_focus = focus.row.clone();
    let progress = tasks.filter(|_| !narrow).map(|(done, total)| {
        let label = format!("{done}/{total}");
        let summary = format!("Tasks: {done} of {total} complete");
        div()
            .id(SharedString::from(format!("sessions.row.{id}.tasks")))
            .test_support()
            .aria_label(summary.clone())
            .tooltip(move |window, cx| Tooltip::new(summary.clone()).build(window, cx))
            .flex_none()
            .font_family(mono(cx))
            .text_size(text::label())
            .text_color(t.muted)
            .child(label)
    });

    let sub_right_color = match meta.sub_right_signal {
        Some(Signal::Wait) => t.wait,
        Some(Signal::Ready) => t.ready,
        Some(Signal::Fail) => t.fail,
        _ => t.muted,
    };

    let sub_right_text: SharedString = if narrow {
        match meta.sub_right.as_str() {
            "Status unavailable" => "Unavailable".into(),
            "Loading status…" => "Loading…".into(),
            "Host offline" => "Offline".into(),
            _ => meta.sub_right.into(),
        }
    } else {
        meta.sub_right.into()
    };
    let sub_right_max = if narrow {
        rail::SUB_RIGHT_NARROW_MAX
    } else {
        rail::sub_right_max()
    };

    let trailing_right = if meta.changed > 0 && meta.sub_right_signal.is_none() {
        let s = if meta.changed == 1 { "" } else { "s" };
        Some(
            div()
                .id(SharedString::from(format!(
                    "sessions.row.{label_id}.changed"
                )))
                .test_support()
                .aria_label(SharedString::from(format!(
                    "{} changed file{s}",
                    meta.changed
                )))
                .min_w_0()
                .max_w(sub_right_max)
                .truncate()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(sub_right_color)
                .child(sub_right_text)
                .into_any_element(),
        )
    } else if meta.active {
        Some(
            div()
                .min_w_0()
                .max_w(sub_right_max)
                .truncate()
                .font_family(mono(cx))
                .text_color(sub_right_color)
                .child(sub_right_text)
                .into_any_element(),
        )
    } else if meta.sub_right_signal == Some(Signal::Ready) {
        Some(
            div()
                .flex_none()
                .font_family(mono(cx))
                .text_size(text::label())
                .text_color(t.ready)
                .child("Ready")
                .into_any_element(),
        )
    } else {
        None
    };

    let leading: AnyElement = if editable {
        ui::signal_dot(meta.signal, cx).into_any_element()
    } else {
        div()
            .text_color(t.muted)
            .child(Icon::Home.size(control::ICON))
            .into_any_element()
    };

    let expand_btn = ui::pressable(SharedString::from(format!("sessions.expand.{label_id}")))
        .test_support()
        .role(Role::Button)
        .aria_label(format!("Expand or collapse {title}"))
        .aria_expanded(expanded)
        .child(ui::tree::chevron(expanded))
        .on_hint_click(move |_, window, cx| {
            sessions::set_expanded(&toggle_id, !expanded, cx);
            window.refresh();
            cx.stop_propagation();
        });
    let title_el = div()
        .id(SharedString::from(format!("sessions.row.{label_id}.title")))
        .test_support()
        .flex_1()
        .min_w_0()
        .truncate()
        .text_size(text::body())
        .font_weight(if selected {
            FontWeight::SEMIBOLD
        } else {
            FontWeight::MEDIUM
        })
        .child(title.clone());
    let slot = ui::hover_slot_tabbable(
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::SM)
            .children(progress)
            .children(badge_el)
            .children(trailing_right),
        div()
            .flex()
            .flex_none()
            .items_center()
            .gap(space::XXS)
            .children(rename_button)
            .child(chat_button),
        if selected {
            t.active_bg
        } else {
            t.panel_bg.blend(t.hover)
        },
        focus.action_focused,
    );

    let row = ui::pressable(SharedString::from(format!("sessions.row.{id}")))
        .test_support()
        .track_focus(&focus.row)
        .group(ui::HOVER)
        .relative()
        .role(Role::ListItem)
        .aria_label(title)
        .aria_description(detail.clone())
        .tooltip(move |window, cx| Tooltip::new(detail.clone()).build(window, cx))
        .aria_selected(selected)
        .rounded(radius::ITEM)
        .when(selected, |d| d.bg(t.active_bg))
        .when(!selected, |d| d.hover(|d| d.bg(t.hover)))
        .focus_visible(|d| d.bg(t.hover).shadow(vec![ui::marker(cx)]))
        .on_key_down(move |e, window, cx| {
            if row_focus.is_focused(window)
                && !e.keystroke.modifiers.modified()
                && matches!(e.keystroke.key.as_str(), "enter" | "space")
            {
                cx.stop_propagation();
            }
        })
        .on_hint_click(move |_, window, cx| sessions::select_from_rail(&id, window, cx))
        .when(set.is_none(), |d| d.child(ui::anchor("sessions.row.main")))
        .on_context_menu(move |_| {
            let mut menu = ui::Menu::default().item("New chat", menu_chat.clone());
            if has_repos {
                menu = menu.item("New chat in a repo…", menu_repo_chat.clone());
            }
            if let Some(set) = operations.clone() {
                let add = set.id.clone();
                let archive = set.id.clone();
                let cleanup = set.clone();
                menu = menu
                    .separator()
                    .item("Rename…", context.clone())
                    .item("Add repository…", move |window, cx| {
                        sessions::select(&add, window, cx);
                        sessions::provision::add(window, cx);
                    })
                    .item("Archive…", move |window, cx| {
                        sessions::select(&archive, window, cx);
                        sessions::provision::archive(window, cx);
                    });
                if set.members.iter().any(|member| member.claims_path()) {
                    menu = menu.item("Remove worktrees…", move |window, cx| {
                        sessions::provision::cleanup(cleanup.clone(), window, cx)
                    });
                }
                if set
                    .members
                    .iter()
                    .any(|m| !m.state.usable() || m.stage != Stage::Ready)
                {
                    let missing: Vec<_> = set
                        .members
                        .iter()
                        .filter(|m| !m.state.usable())
                        .map(|m| m.repo.clone())
                        .collect();
                    if !missing.is_empty() {
                        let drop_id = set.id.clone();
                        menu = menu.item("Drop from session", move |_, cx| {
                            sessions::provision::drop_members_now(
                                drop_id.clone(),
                                missing.clone(),
                                cx,
                            );
                        });
                    }
                    menu = menu.item("Provisioning details…", move |window, cx| {
                        sessions::provision::recover(set.clone(), window, cx)
                    });
                }
            }
            menu
        });

    let row = if meta.active {
        row.flex_col()
            .items_start()
            .gap(space::XXS)
            .px(space::MD)
            .py(space::SM)
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .items_center()
                    .gap(space::SM)
                    .child(expand_btn)
                    .child(leading)
                    .child(title_el),
            )
            .child(
                div()
                    .flex()
                    .w_full()
                    .min_w_0()
                    .min_h(rail::meta_row())
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .pl(space::LG)
                    .text_size(text::label())
                    .text_color(t.muted)
                    .font_family(mono(cx))
                    .child(
                        div()
                            .id(SharedString::from(format!(
                                "sessions.row.{label_id}.subLeft"
                            )))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .child(meta.sub_left),
                    )
                    .child(slot),
            )
    } else {
        row.w_full()
            .min_w_0()
            .h(rail::row())
            .gap(space::SM)
            .px(space::MD)
            .child(expand_btn)
            .child(leading)
            .child(title_el)
            .child(slot.h_full())
    };

    div()
        .flex()
        .flex_col()
        .flex_none()
        .rounded(radius::ITEM)
        .border_1()
        .border_color(if selected {
            t.selected_ring
        } else {
            transparent_black()
        })
        .child(row)
        .when(expanded && (has_chats || !members.is_empty()), |d| {
            d.child(
                div()
                    .flex()
                    .flex_col()
                    .pb(space::XS)
                    .children(members)
                    .children(chat_rows)
                    .when(earlier > 0, |d| {
                        let label = format!("Chat history ({earlier})");
                        d.child(
                            ui::quiet_button(
                                SharedString::from(format!("sessions.earlier.{history_id}")),
                                label.clone(),
                                cx,
                            )
                            .test_support()
                            .role(Role::Button)
                            .aria_label(label)
                            .tab_index(0)
                            .on_hint_click(move |_, _, cx| {
                                crate::search::session_chats(&history_id, cx)
                            }),
                        )
                    }),
            )
        })
        .into_any_element()
}

fn member_row(
    name: String,
    path: &str,
    state: MemberState,
    member: Option<(&str, &str)>,
    shared_branch: Option<&str>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let status = Repo::get(cx, path).and_then(Repo::status);
    let branch = status
        .and_then(|s| s.branch.clone())
        .filter(|branch| Some(branch.as_str()) != shared_branch);
    let sync = status.map(sync_label).unwrap_or_default();
    let changed = status.map_or(0, |s| s.changes.len());
    let detail = match state {
        MemberState::Ready => status.and_then(|s| s.in_progress.as_ref()).map(operation),
        state if state.is_gone() => Some("Worktree removed"),
        state => Some(state.label()),
    };
    let project_repo = member.map(|(_, repo)| repo).unwrap_or(path).to_owned();
    let member_owned = member.map(|(s, r)| (s.to_owned(), r.to_owned()));
    div()
        .id(SharedString::from(format!("sessions.member.{path}")))
        .when(member.is_some(), |d| {
            d.tab_index(0)
                .focus_visible(|s| s.shadow(vec![ui::marker(cx)]))
        })
        .on_context_menu(move |_| {
            let open_repo = project_repo.clone();
            let menu = ui::Menu::default().item("Project settings…", move |_, cx| {
                crate::settings::open_project(cx, open_repo.clone());
            });
            let Some((session, repo)) = member_owned.clone() else {
                return menu;
            };
            if state.usable() {
                menu.separator()
                    .item("Remove from session…", move |window, cx| {
                        sessions::select(&session, window, cx);
                        sessions::provision::remove_member(repo.clone(), window, cx);
                    })
            } else {
                let archive_id = session.clone();
                menu.separator()
                    .item("Drop from session", move |_, cx| {
                        sessions::provision::drop_members_now(
                            session.clone(),
                            vec![repo.clone()],
                            cx,
                        );
                    })
                    .item("Archive session", move |_, cx| {
                        sessions::provision::archive_now(archive_id.clone(), cx);
                    })
            }
        })
        .test_support()
        .role(Role::ListItem)
        .aria_label(name.clone())
        .flex()
        .items_center()
        .gap(space::XS)
        .h(segment::height())
        .pl(space::XL)
        .pr(space::MD)
        .text_size(text::small())
        .text_color(t.fg)
        .child(div().min_w_0().truncate().child(name))
        .when_some(branch, |d, branch| {
            d.child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_family(mono(cx))
                    .text_size(text::label())
                    .text_color(t.muted)
                    .child(branch),
            )
        })
        .child(div().flex_1())
        .when(!sync.is_empty(), |d| {
            d.child(
                div()
                    .flex_none()
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(sync),
            )
        })
        .when(changed > 0, |d| {
            d.child(
                div()
                    .id(ElementId::Name("changed".into()))
                    .flex_none()
                    .font_family(mono(cx))
                    .text_color(t.muted)
                    .child(format!("●{changed}")),
            )
        })
        .when_some(detail, |d, detail| {
            d.child(
                div()
                    .flex_none()
                    .text_size(text::letter())
                    .text_color(t.wait)
                    .child(detail),
            )
        })
        .into_any_element()
}

fn sync_label(status: &RepoStatus) -> String {
    [("↑", status.ahead), ("↓", status.behind)]
        .into_iter()
        .filter(|(_, n)| *n > 0)
        .map(|(arrow, n)| format!("{arrow}{n}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn operation(op: &InProgress) -> &'static str {
    match op {
        InProgress::Merge => "MERGING",
        InProgress::Rebase => "REBASING",
        InProgress::CherryPick => "CHERRY-PICKING",
        InProgress::Revert => "REVERTING",
        InProgress::Bisect => "BISECTING",
    }
}

pub(super) fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    let text = label.into().to_uppercase();
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(text)
}
