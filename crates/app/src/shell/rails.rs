//! The Stillness left rail (full and slim) and right rail (Working now, Events, Processes).

mod left;
mod right;
mod session_row;

use detached_core::plugins::Plugin;
use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, Div, FontWeight, InteractiveElement, IntoElement, ParentElement, Role,
    SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::doc::Doc;
use kernel::workspace::Workspace;

use super::data;
use super::{ShellView, Side};
use crate::{actions, dock, files, sessions};
use ui::key_hints::HintClick;
use ui::theme::{control, mono, rail};
use ui::{self, Icon, Signal, radius, space, text, theme};

pub(super) use left::{LeftData, SessionFocus, full_left};
pub(super) use right::right_rail;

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

pub(super) fn section_label(label: impl Into<SharedString>, cx: &App) -> Div {
    let text = label.into().to_uppercase();
    div()
        .text_size(text::label())
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(theme(cx).muted)
        .child(text)
}
