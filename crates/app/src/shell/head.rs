//! The mission in the line over the window: its name, its repositories, what is done with it.

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::basis::{Icon, row, small, target};
use kit::controls::{Menu, icon_button, item, menu, menu_button, tip};

use super::Shell;
use super::menu::marked;
use super::missions::{Spot, acts};
use crate::keymap::act_item;
use crate::{chat, dock, pages, repos, sessions};

pub(super) fn head(shell: &Shell, cx: &mut Context<Shell>) -> impl IntoElement + use<> {
    let w = Workspace::get(cx);
    let (id, name) = (w.session_id().to_string(), w.session_name().to_string());
    let repos = repositories(cx);
    let named = id != MAIN;
    let field = shell.name_field(&id, Spot::Head, cx);
    let renames = field.is_some();
    let title = match field {
        Some(field) => div().flex_1().min_w_0().child(field).into_any_element(),
        None => name_of(name, &id, cx),
    };
    let back = match named {
        true => dock::beside_first(cx).then(|| {
            icon_button("mission.back", Icon::Chat, "Back to the mission's chat")
                .on_click(|_, w, cx| dock::show_first(w, cx))
        }),
        false => Some(
            icon_button("mission.home", Icon::Home, "Back to Home")
                .on_click(|_, w, cx| pages::open(pages::TODAY, w, cx)),
        ),
    };
    let repos = (!repos.is_empty()).then(|| {
        let open = |w: &mut Window, cx: &mut App| {
            dock::open_doc(Doc::SessionOverview, true, w, cx);
        };
        div()
            .id("mission.repos")
            .test_support()
            .aria_label(repos.clone())
            .relative()
            .min_w_0()
            // The title gives way last.
            .flex_shrink(1e6)
            .cursor_pointer()
            .tooltip(tip(repos.clone()))
            .on_click(move |_, w, cx| open(w, cx))
            .child(small(repos).faint())
            .child(target(None, Some("Repositories".into())))
    });
    let this = cx.entity().downgrade();
    let more = menu_button(icon_button("mission.more", Icon::More, "More"), move |cx| {
        mission_menu(this.clone(), cx)
    });
    row()
        .id("mission.head")
        .test_support()
        .when(renames, |d| d.flex_1().flex_grow(1e6))
        .child(div().flex_none().child(small("/").faint()))
        .children(back)
        .child(title)
        .when(!renames, |d| {
            d.children(repos).children(shell.head.iter().cloned())
        })
        .child(marked(more, "mission.more"))
}

fn name_of(name: String, id: &str, cx: &mut Context<Shell>) -> AnyElement {
    let rename = id.to_string();
    let named = id != MAIN && Workspace::get(cx).scope().is_connected();
    let name = SharedString::from(name);
    div()
        .id("title.session")
        .test_support()
        .aria_label(name.clone())
        .relative()
        .min_w_0()
        .tooltip(tip(name.clone()))
        .child(small(name.clone()).strong())
        .when(named, |d| {
            d.cursor_text()
                .child(target(None, Some(name)))
                .on_click(cx.listener(move |shell, _, window, cx| {
                    shell.rename(&rename, Spot::Head, window, cx);
                }))
        })
        .into_any_element()
}

/// The names of the mission's repositories and the branch they share.
fn repositories(cx: &App) -> SharedString {
    let w = Workspace::get(cx);
    let set = w.sessions().iter().find(|s| s.id == w.session_id());
    let Some(set) = set else {
        let names: Vec<_> = w.session_repos().iter().map(|r| r.name.as_str()).collect();
        return names.join(", ").into();
    };
    let names = set.members.iter().map(|m| w.name_of(&m.repo));
    let names = names.collect::<Vec<_>>().join(", ");
    let branch = set.members.first().and_then(|m| m.branch.as_ref());
    match branch.filter(|b| set.members.iter().all(|m| m.branch.as_ref() == Some(*b))) {
        Some(branch) => format!("{names} · {branch}").into(),
        None => names.into(),
    }
}

fn shown_chat(cx: &App) -> Option<Entity<chat::Chat>> {
    match &dock::chat(cx)?.read(cx).doc {
        Doc::Chat { repo, n } => chat::find(repo, *n, cx),
        _ => None,
    }
}

fn mission_menu(shell: gpui_kit::WeakEntity<Shell>, cx: &mut App) -> Menu {
    let w = Workspace::get(cx);
    let set = w
        .sessions()
        .iter()
        .find(|s| s.id == w.session_id())
        .cloned();
    let mut menu = match &set {
        Some(set) => acts(set, Spot::Head, shell, cx),
        None => main_acts(cx),
    };
    let Some(chat) = shown_chat(cx) else {
        return menu;
    };
    let find = act_item("find.here", "Find in the chat", cx).on_click(dock::find_in_chat);
    menu = chat::chat_items(&chat, cx)
        .into_iter()
        .fold(menu.line().item(find), Menu::item);
    let off =
        (!Workspace::get(cx).scope().is_connected()).then_some("Its machine is not connected");
    let agent = chat::agent_items(&chat, cx);
    let menu = agent.into_iter().fold(menu.line(), Menu::item);
    menu.item(
        item("save", "Use these settings for new missions")
            .grey(off)
            .on_click(move |_, cx| chat::command(&chat, ChatAction::SaveDefaults, cx)),
    )
}

/// What is done with all repositories.
fn main_acts(cx: &App) -> Menu {
    let off =
        (!Workspace::get(cx).scope().is_connected()).then_some("Its machine is not connected");
    menu()
        .item(
            item("chat", "New chat")
                .grey(off)
                .on_click(|_, cx| chat::new_session_chat(cx)),
        )
        .item(
            item("repo", "New mission here")
                .grey(off)
                .on_click(chat::new_mission_here),
        )
        .line()
        .item(item("room", "Repositories").on_click(sessions::open_mission))
        .item(
            item("add-repositories", "Add repositories…")
                .grey(off)
                .on_click(repos::open_add),
        )
        .item(act_item("session.adopt", "Adopt worktrees…", cx).grey(off))
}

/// The first of the panel's strip while the chat has no place beside it.
pub(super) fn back_to_chat() -> impl IntoElement {
    kit::controls::button("mission.toChat", "Back to the chat")
        .icon(Icon::Chat)
        .on_click(|_, w, cx| dock::to_chat(w, cx))
}

/// Gives the panel the whole page, and back.
pub(super) fn wide(cx: &App) -> impl IntoElement + use<> {
    let is_wide = dock::place(cx).fill != dock::Fill::Beside;
    let word = if is_wide { "Beside the chat" } else { "Wide" };
    icon_button("mission.panel.wide", Icon::Square, word)
        .picked(is_wide)
        .on_click(|_, w, cx| dock::toggle_fill(dock::Fill::Page, w, cx))
}
