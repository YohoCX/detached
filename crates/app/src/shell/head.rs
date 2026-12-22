//! The top of a mission: its name, its repositories, what is done with it, the panel.

use detached_core::sessions::MAIN;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, Entity, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
};
use kernel::calls::ChatAction;
use kernel::doc::Doc;
use kernel::workspace::Workspace;
use kit::basis::{Icon, small};
use kit::controls::{Menu, icon_button, item, menu_button};
use kit::frame::grab;
use kit::tokens::{height, space};

use super::Shell;
use super::menu::hinted;
use super::missions::{Spot, acts, main_acts};
use crate::{actions, chat, dock, util};
use ui::key_hints::over;

pub(super) fn head(
    shell: &Shell,
    panel_shown: bool,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
    let w = Workspace::get(cx);
    let (id, name) = (w.session_id().to_string(), w.session_name().to_string());
    let repos = repositories(cx);
    let named = id != MAIN;
    let title = match shell.name_field(&id, Spot::Head, cx) {
        Some(field) => div().w_full().child(field).into_any_element(),
        None => name_of(name, &id, cx),
    };
    let back = dock::beside_first(cx).then(|| {
        hinted(
            "Back to the mission's chat",
            icon_button("mission.back", Icon::Chat, "Back to the mission's chat"),
            |w, cx| dock::show_first(w, cx),
        )
    });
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
            .cursor_pointer()
            .tooltip(ui::tooltip::for_text(repos.clone()))
            .on_click(move |_, w, cx| open(w, cx))
            .child(small(repos).faint())
            .child(over("Repositories", move |_, w, cx| open(w, cx)))
    });
    let shell = cx.entity().downgrade();
    let more = menu_button(icon_button("mission.more", Icon::More, "More"), move |cx| {
        mission_menu(shell.clone(), cx)
    });
    let word = if panel_shown {
        "Hide the panel"
    } else {
        "Show the panel"
    };
    grab("mission.head", window, cx)
        .test_support()
        .flex_none()
        .h(height::head())
        .pl(space::LG + space::XS)
        .pr(space::MD)
        .children(back)
        .child(title)
        .children(repos.filter(|_| named || panel_shown))
        .child(div().flex_1())
        .child(more)
        .child(hinted(
            "Terminal",
            kit::controls::button("mission.terminal", "Terminal").icon(Icon::Terminal),
            |w, cx| actions::dispatch(w, cx, "panel.terminal"),
        ))
        .child(hinted(
            word,
            icon_button("mission.panel.hide", Icon::PanelRight, word).plain(),
            |w, cx| actions::dispatch(w, cx, "panel.rightRail"),
        ))
}

fn name_of(name: String, id: &str, cx: &mut Context<Shell>) -> AnyElement {
    let rename = id.to_string();
    let named = id != MAIN;
    div()
        .id("title.session")
        .test_support()
        .aria_label(SharedString::from(name.clone()))
        .min_w_0()
        .child(small(name).strong())
        .when(named, |d| {
            d.cursor_text()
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
    let names: Vec<_> = match set {
        Some(set) => set
            .members
            .iter()
            .map(|m| util::folder_name(w.name_of(&m.repo)))
            .collect(),
        None => w.session_repos().iter().map(|r| r.name.as_str()).collect(),
    };
    names.join(", ").into()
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
        Some(set) => acts(set, Spot::Head, shell),
        None => main_acts(),
    };
    let Some(chat) = shown_chat(cx) else {
        return menu;
    };
    let (entry, continues) = {
        let chat = chat.read(cx);
        let entry = chat.current().map(|s| s.read(cx).entry_id().to_string());
        let entry = entry.filter(|_| chat.can_restart(cx));
        (entry, chat.can_continue_in_terminal(cx))
    };
    let (restart, terminal, save) = (chat.clone(), chat.clone(), chat);
    menu = menu.line().item(
        item("restart", "Restart the agent")
            .disabled(entry.is_none())
            .on_click(move |_, cx| {
                if let Some(entry) = entry.clone() {
                    chat::command(&restart, ChatAction::Restart { entry }, cx);
                }
            }),
    );
    menu.item(
        item("terminal", "Continue in a terminal")
            .disabled(!continues)
            .on_click(move |window, cx| chat::continue_in_terminal(&terminal, window, cx)),
    )
    .item(
        item("save", "Use these settings for new missions")
            .on_click(move |_, cx| chat::command(&save, ChatAction::SaveDefaults, cx)),
    )
}

/// The first of the panel's strip while the chat has no place beside it.
pub(super) fn back_to_chat() -> impl IntoElement {
    hinted(
        "Back to chat",
        kit::controls::button("mission.toChat", "Back to chat").icon(Icon::Chat),
        |w, cx| {
            dock::set_place(|place| place.fill = dock::Fill::Beside, w, cx);
            dock::focus_chat(w, cx);
        },
    )
}

/// Gives the panel the whole page, and back.
pub(super) fn wide(cx: &App) -> impl IntoElement + use<> {
    let is_wide = dock::place(cx).fill != dock::Fill::Beside;
    let word = if is_wide { "Beside the chat" } else { "Wide" };
    hinted(
        word,
        icon_button("mission.panel.wide", Icon::Square, word).picked(is_wide),
        |w, cx| dock::toggle_fill(dock::Fill::Page, w, cx),
    )
}
