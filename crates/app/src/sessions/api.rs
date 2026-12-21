//! What other verticals call on `sessions`.

use detached_core::sessions::{MAIN, Workset};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{App, IntoElement, Styled, Window};
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use ui::{self, Icon};

pub(crate) use super::overview::{open_review, open_workers_for_chat};
use super::{finish, provision};
use crate::{actions, dock};

pub(crate) fn open_archive(window: &mut Window, cx: &mut App) {
    dock::show(Doc::SessionArchive, window, cx);
}

pub(crate) fn expanded(cx: &App) -> Vec<String> {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    kernel::ui_state::get::<Vec<String>>(&key, cx).unwrap_or_else(|| {
        kernel::ui_state::get::<String>(&key, cx)
            .filter(|id| !id.is_empty())
            .into_iter()
            .collect()
    })
}

pub(crate) fn set_expanded(id: &str, open: bool, cx: &mut App) {
    let key = Workspace::get(cx).scope().id().ui_key("sidebar.open", &[]);
    let mut list = expanded(cx);
    if open {
        if !list.iter().any(|s| s == id) {
            list.push(id.to_owned());
        }
    } else {
        list.retain(|s| s != id);
    }
    kernel::ui_state::set(&key, list, cx);
}

pub(crate) fn select(id: &str, window: &mut Window, cx: &mut App) {
    provision::dismiss_new(cx);
    set_expanded(id, true, cx);
    crate::window::enter_session(window, cx);
    let w = Workspace::get(cx);
    if w.session_id() == id && w.shown() == Some(&Doc::SessionArchive) {
        dock::show(Doc::SessionOverview, window, cx);
    } else {
        Workspace::global(cx).update(cx, |w, cx| w.switch_session(id, cx));
    }
}

pub(crate) fn select_from_rail(id: &str, window: &mut Window, cx: &mut App) {
    if Workspace::get(cx).session_id() == id
        && crate::window::current_view(window, cx) == Some(crate::window::ShellView::Session)
    {
        open_room(id, window, cx);
    } else {
        resume(id, window, cx);
    }
}

pub(crate) fn resume(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    let w = Workspace::get(cx);
    if w.session_id() == id && w.session_tab_only() {
        let scope = w.scope().id().clone();
        let id = id.to_owned();
        window.defer(cx, move |window, cx| {
            let w = Workspace::get(cx);
            if *w.scope().id() == scope && w.session_id() == id && w.session_tab_only() {
                let area = dock::area(window, cx);
                if dock::docs(area.read(cx)).is_empty() {
                    open_room(&id, window, cx);
                }
            }
        });
    }
}

pub(crate) fn open_room(id: &str, window: &mut Window, cx: &mut App) {
    select(id, window, cx);
    let w = Workspace::get(cx);
    if w.session_id() != id {
        return;
    }
    if !w.session_tab_only() {
        let scope = w.scope().id().clone();
        Workspace::global(cx).update(cx, |w, cx| {
            w.show_in_scope(scope, id.into(), Doc::SessionOverview, true, cx)
        });
    } else if let Some(chat) = crate::chat::chats_of(w.scope().id(), id, cx)
        .into_iter()
        .find(|c| c.conductor)
    {
        chat.open(cx);
    } else {
        crate::chat::new_session_chat(cx);
    }
}

pub(crate) fn shared_branch(set: &Workset) -> Option<&str> {
    let branch = set.members.first()?.branch.as_deref()?;
    set.members
        .iter()
        .all(|m| m.branch.as_deref() == Some(branch))
        .then_some(branch)
}

pub(crate) fn more_menu(cx: &App) -> ui::DrawnMenu {
    let w = Workspace::get(cx);
    let main = w.session_id() == MAIN;
    let mut menu = ui::DrawnMenu::default();
    if !w.session_tab_only() {
        let room = if main { "Checkouts" } else { "Session room" };
        menu = menu.item(room, |w, cx| {
            dock::open_doc(Doc::SessionOverview, true, w, cx)
        });
    }
    if main {
        menu = crate::repos::add_folder_items(menu);
    } else {
        menu = menu.item("Rename session…", |w, cx| {
            actions::dispatch(w, cx, "session.rename")
        });
        if actions::find("session.addRepo").is_some() {
            menu = menu.item("Add repository…", |w, cx| {
                actions::dispatch(w, cx, "session.addRepo")
            });
        }
        if actions::find("session.archiveCurrent").is_some() {
            menu = menu.item("Archive session…", |w, cx| {
                actions::dispatch(w, cx, "session.archiveCurrent")
            });
        }
    }
    if !main {
        let id = w.session_id().to_string();
        let title = w
            .sessions()
            .iter()
            .find(|set| set.id == id)
            .map_or_else(|| id.clone(), |set| set.name.clone());
        menu = menu.item(format!("Finish {title}…"), move |window, cx| {
            finish::open(Some(id.clone()), window, cx);
        });
    }
    menu.item("Session archive", open_archive)
}

pub(crate) fn more_button(
    menu: ui::DrawnMenu,
    window: &mut Window,
    cx: &mut App,
) -> impl IntoElement + use<> {
    menu.button(
        "session.actions",
        ui::titled(
            ui::icon_button("session.more", Icon::More, cx)
                .h(ui::theme::segment::height())
                .min_w(ui::theme::segment::height())
                .px(ui::space::XS),
            "Session actions",
        )
        .test_support(),
        window,
        cx,
    )
}
