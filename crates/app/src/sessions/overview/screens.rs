//! Room popup screens: Changes (Mod+3), Preview (Mod+4), Council (Mod+5), CI (Mod+I) and
//! Processes & Files (Mod+6). Their state lives in entities created on open and dropped on close.

use detached_core::sessions::MAIN;
use detached_core::types::RepoInfo;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, FontWeight, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::doc::Location;
use kernel::workspace::Workspace;

use super::changes::WorkingChanges;
use crate::dock;
use crate::shell::popups::{QuickLookItem, open_quick_look};
use ui::key_hints::HintClick;
use ui::theme::room as room_size;
use ui::{self, Screen, Signal, radius, space, text, theme};

mod ci;
mod council;
mod preview;
mod processes;

pub(crate) use ci::toggle_ci;
pub(crate) use council::toggle_council;
pub(crate) use preview::toggle_preview;
pub(crate) use processes::toggle_processes;

const FAMILY: &str = "room";

fn toggle_room(
    id: &'static str,
    build: impl FnOnce(&mut App) -> Screen,
    window: &mut Window,
    cx: &mut App,
) {
    let Some(overlay) = ui::overlay::of(window, cx) else {
        return;
    };
    if overlay.read(cx).active() == Some(id) {
        overlay.update(cx, |o, cx| o.close(window, cx));
        return;
    }
    ui::screen::toggle(build(cx), window, cx);
}

pub(super) fn screen_repos(cx: &App) -> Vec<RepoInfo> {
    let w = Workspace::get(cx);
    if w.session_id() == MAIN {
        let focused = dock::active_repo(cx);
        w.session_repos()
            .iter()
            .find(|r| focused.as_deref() == Some(r.path.as_str()))
            .or_else(|| w.session_repos().first())
            .cloned()
            .into_iter()
            .collect()
    } else {
        w.session_repos().to_vec()
    }
}

fn open_source(repo: &str, path: &str, window: &mut Window, cx: &mut App) {
    ui::overlay::close(window, cx);
    crate::files::open(
        cx,
        Location {
            repo: repo.to_owned(),
            path: path.to_owned(),
            rev: None,
            line: None,
            doc: None,
        },
    );
}

fn build_changes_screen(cx: &mut App) -> Screen {
    let changes = cx.new(WorkingChanges::new);
    let repos = screen_repos(cx);
    let mut screen = Screen::new("room.changes", "Changes")
        .action("panel.changes")
        .family(FAMILY)
        .empty("No changes.")
        .open_label("Open diff")
        .detail_fixed();

    if repos.len() > 1 {
        let all = changes.clone();
        screen = screen.section("All", move |cx| all.read(cx).rows(None, cx));
        for repo in repos {
            let c = changes.clone();
            let path = repo.path;
            screen = screen.section(repo.name, move |cx| c.read(cx).rows(Some(&path), cx));
        }
    } else {
        let all = changes.clone();
        screen = screen.section("Changes", move |cx| all.read(cx).rows(None, cx));
    }

    let detail_changes = changes.clone();
    let empty_changes = changes.clone();
    let primary_changes = changes.clone();
    screen
        .detail(move |row, _, cx| {
            detail_changes.update(cx, |c, cx| c.select_row(&row.id, cx));
            detail_changes.clone().into_any_element()
        })
        .detail_empty(move |_, cx| {
            empty_changes.update(cx, WorkingChanges::show_empty);
            empty_changes.clone().into_any_element()
        })
        .open_tab("Open as tab", |window, cx| {
            ui::overlay::close(window, cx);
            dock::open("changes", window, cx);
        })
        .primary("Send notes", move |window, cx| {
            primary_changes.update(cx, |c, cx| c.submit_primary(window, cx));
        })
        .watch(&changes)
}

pub(crate) fn toggle_changes(window: &mut Window, cx: &mut App) {
    toggle_room("room.changes", build_changes_screen, window, cx);
}

pub(super) fn open_changes(window: &mut Window, cx: &mut App) {
    ui::overlay::close(window, cx);
    toggle_changes(window, cx);
}

/// Renders a room-header count chip whose tooltip carries its chord.
pub(super) fn count_chip(
    id: &'static str,
    action: &'static str,
    label: String,
    signal: Option<Signal>,
    cx: &App,
) -> AnyElement {
    let t = theme(cx);
    let desc = crate::keymap::chord_for(action, cx);
    ui::titled_action(
        ui::quiet_button(id, "", cx)
            .h(room_size::chip())
            .px(space::SM)
            .rounded(radius::ITEM)
            .gap(space::XS)
            .children(signal.map(|s| ui::signal_dot(s, cx)))
            .child(
                div()
                    .text_size(text::label())
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(t.fg)
                    .child(label.clone()),
            ),
        label,
        action,
    )
    .when(!desc.is_empty(), |d| d.aria_description(desc))
    .test_support()
    .on_hint_click(move |_, w, cx| crate::actions::dispatch(w, cx, action))
    .into_any_element()
}
