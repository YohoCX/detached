//! The full left rail: navigation, machine filter, sessions list, plugins, quota and footer.

use std::collections::HashMap;

use detached_core::adapters::QUOTA_PROVIDERS;
use detached_core::limits::Snapshot;
use detached_core::plugins::{Plugin, State as PluginState};
use detached_core::update::Install;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Entity, FocusHandle, FontWeight, InteractiveElement, IntoElement,
    ParentElement, Role, SharedString, StatefulInteractiveElement, Styled, div,
    prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::update::{State, Update};
use kernel::waiting::Entry;
use kernel::workspace::Workspace;

use super::session_row::session_row;
use super::{explorer_fold_button, nav_item, plugin_row, section_label};
use crate::shell::overview::OverviewState;
use crate::shell::{self, ShellView};
use crate::{actions, dock, keymap, sessions, settings, util, waiting};
use ui::key_hints::HintClick;
use ui::theme::{control, rail, segment};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(in crate::shell) struct SessionFocus {
    pub row: FocusHandle,
    pub rename: FocusHandle,
    pub chat: FocusHandle,
    pub action_focused: bool,
}

pub(in crate::shell) struct LeftData<'a> {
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

pub(in crate::shell) fn full_left(d: LeftData<'_>, cx: &App) -> AnyElement {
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
    let provisional = new
        .as_ref()
        .filter(|_| {
            !w.sessions()
                .iter()
                .any(|s| s.visible() && saved == Some(s.id.as_str()))
        })
        .map(|(name, _)| name.as_str());

    let nav = nav_section(&d, in_overview, repos_active, cx);
    let mut focused_summary: Option<(String, Vec<String>)> = None;
    let sessions = sessions_section(
        selected_session,
        selected_chat,
        provisional,
        &d,
        &mut focused_summary,
        cx,
    );
    let plugins = plugins_section(d.plugins, cx);
    let show_machine_filter = in_overview && d.waiting_count > 0 && waiting::has_remote(cx);
    let middle = div()
        .id("rail.scroll")
        .flex()
        .flex_col()
        .flex_1()
        .min_h_0()
        .overflow_y_scroll()
        .gap(space::LG)
        .when(show_machine_filter, |el| {
            el.child(machine_filter_section(&d, cx))
        })
        .child(sessions)
        .children(plugins);
    let bottom = bottom_section(archived, focused_summary, &d, cx);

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

fn nav_section(d: &LeftData<'_>, in_overview: bool, repos_active: bool, cx: &App) -> AnyElement {
    let w = Workspace::get(cx);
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

    div()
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
                    .tooltip(ui::tooltip::for_text(tip))
            }),
        )
        .into_any_element()
}

fn sessions_section(
    selected_session: Option<&str>,
    selected_chat: Option<&Doc>,
    provisional: Option<&str>,
    d: &LeftData<'_>,
    focused_summary: &mut Option<(String, Vec<String>)>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let w = Workspace::get(cx);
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
    let main_row = session_row(
        None,
        selected_session,
        selected_chat,
        &expanded,
        d,
        focused_summary,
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
                d,
                focused_summary,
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
        .when_some(provisional, |list, name| {
            list.child(
                div()
                    .id("sessions.provisional")
                    .test_support()
                    .role(Role::ListItem)
                    .aria_label(name.to_owned())
                    .aria_selected(true)
                    .flex()
                    .w_full()
                    .min_w_0()
                    .overflow_hidden()
                    .px(space::MD)
                    .py(space::SM)
                    .rounded(radius::ITEM)
                    .bg(t.active_bg)
                    .text_size(text::body())
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(div().flex_1().min_w_0().truncate().child(name.to_owned())),
            )
        })
        .children(other_rows);

    div()
        .flex()
        .flex_col()
        .gap(space::XS)
        .child(sessions_head)
        .child(sessions_rows)
        .into_any_element()
}

fn plugins_section(plugins: &[Plugin], cx: &App) -> Option<AnyElement> {
    let t = theme(cx);
    let enabled_plugins: Vec<_> = plugins
        .iter()
        .filter(|p| p.state == PluginState::On && !p.shadowed && !p.manifest.tabs.is_empty())
        .collect();
    (!enabled_plugins.is_empty()).then(|| {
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
            .into_any_element()
    })
}

fn machine_filter_section(d: &LeftData<'_>, cx: &App) -> AnyElement {
    let t = theme(cx);
    let selected = &d.overview.read(cx).machine_filter;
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
                            .filter(|r| row.machine.as_ref().is_none_or(|m| *m == r.scope.machine))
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
                        .when(active, |s| s.bg(t.active_bg))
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
        )
        .into_any_element()
}

fn quota_section(quota: Option<&Snapshot>, cx: &App) -> Option<AnyElement> {
    let t = theme(cx);
    let quota_rows: Vec<_> = quota
        .into_iter()
        .flat_map(|snapshot| {
            QUOTA_PROVIDERS
                .into_iter()
                .filter(|provider| {
                    kernel::session::limits::supported(
                        provider,
                        Workspace::get(cx).scope().id(),
                        cx,
                    )
                })
                .filter_map(|provider| {
                    util::quota_summary(provider, snapshot.current(provider.id), cx).map(|row| {
                        row.role(Role::Button)
                            .cursor_pointer()
                            .hover(|s| s.bg(t.hover))
                            .on_hint_click(|_, w, cx| actions::dispatch(w, cx, "panel.usage"))
                    })
                })
        })
        .collect();
    (!quota_rows.is_empty()).then(|| {
        div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .children(quota_rows)
            .into_any_element()
    })
}

fn footer_bar(archived: bool, narrow: bool, has_divider: bool, cx: &App) -> AnyElement {
    let t = theme(cx);
    let w = Workspace::get(cx);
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
        .tooltip(ui::tooltip::for_text(archive_tip))
        .h(segment::height())
        .px(space::MD)
        .rounded(radius::ITEM)
        .text_size(text::small())
        .font_weight(FontWeight::MEDIUM)
        .text_color(if archived { t.fg } else { t.muted })
        .when(archived, |b| b.bg(t.active_bg))
        .when(!archived, |b| b.hover(|s| s.bg(t.hover).text_color(t.fg)))
        .on_hint_click(|_, w, cx| {
            shell::enter_session(w, cx);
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
        .when(!narrow && !settings_chord.is_empty(), |b| {
            b.child(ui::kbd(settings_chord, cx))
        })
        .child(ui::anchor("rail.settings"));

    div()
        .flex()
        .flex_none()
        .min_w_0()
        .overflow_hidden()
        .items_center()
        .justify_between()
        .gap(space::XS)
        .pt(space::SM)
        .when(has_divider, |f| f.border_t_1().border_color(t.line))
        .child(archive_btn)
        .child(settings_btn)
        .into_any_element()
}

/// An offered release, with the download's percent; a click opens the Updates page.
fn update(cx: &App) -> Option<impl IntoElement + use<>> {
    let u = Update::global(cx).read(cx);
    let v = &u.release.as_ref()?.version;
    let t = theme(cx);
    let percent = match (&u.install, &u.state) {
        (Some(Install::Deb), _) | (_, State::Ready) => None,
        (_, s) => s.percent(),
    };
    let label = match (&u.install, &u.state) {
        (Some(Install::Deb), _) => format!("Detached {v} is out"),
        (_, State::Ready) => format!("Update to {v} ready"),
        _ => percent.map_or_else(|| format!("Update to {v}"), |p| format!("Updating {p}%")),
    };
    let busy = matches!(
        u.state,
        State::Downloading { .. } | State::Verifying | State::Installing
    );
    Some(
        ui::pressable("update")
            .test_support()
            .h(segment::height())
            .px(space::MD)
            .gap(space::XS)
            .rounded(radius::ITEM)
            .text_size(text::small())
            .hover(|s| s.bg(t.hover))
            .role(Role::Button)
            .aria_label(label.clone())
            .aria_description("Open updates")
            .tooltip(ui::tooltip::for_text("Open updates"))
            .tab_index(0)
            .text_color(t.accent)
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when(busy, |d| d.child(ui::spinner(t.accent)))
            .map(|d| match percent {
                Some(p) => d.child("Updating").child(
                    ui::metric(format!("{p}%"), theme::status::percent_min(), cx).text_right(),
                ),
                None => d.child(label),
            })
            .on_hint_click(|_, _, cx| settings::open(cx, "updates")),
    )
}

fn bottom_section(
    archived: bool,
    focused_summary: Option<(String, Vec<String>)>,
    d: &LeftData<'_>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let quota = quota_section(d.quota, cx);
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
    let footer = footer_bar(
        archived,
        d.narrow,
        quota.is_some() || keyboard_summary.is_some(),
        cx,
    );

    div()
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
        .children(update(cx))
        .child(footer)
        .child(ui::anchor("rail.quota"))
        .into_any_element()
}
