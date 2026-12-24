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
use kit::Tone;
use kit::basis::{Icon, row, small, target};
use kit::controls::{Menu, icon_button, item, menu, menu_button, tip};
use kit::frame::{grab, lights, window_buttons};
use kit::tokens::{DOT, height, space};

use super::Shell;
use super::menu::{marked, menu_button as show_menu};
use super::missions::{Spot, acts};
use crate::{actions, chat, dock, pages, repos, sessions, util};

pub(super) fn head(
    shell: &Shell,
    panel_shown: bool,
    (top_left, top_right): (bool, bool),
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> impl IntoElement + use<> {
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
    let word = if panel_shown {
        "Hide the panel"
    } else {
        "Show the panel"
    };
    let panel = icon_button("mission.panel.hide", Icon::PanelRight, word)
        .plain()
        .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.rightRail"));
    let lead = top_left
        .then(|| lights("mission.head.lights", window, cx))
        .flatten();
    let has_lights = lead.is_some();
    let controls = top_right.then(|| window_buttons(window, cx)).flatten();
    let drag = grab("mission.head.grab", window, cx)
        .test_support()
        .flex_1()
        .h_full();
    let term_btn = kit::controls::button("mission.terminal", "Terminal")
        .icon(Icon::Terminal)
        .toggles(crate::terminal::is_open(cx))
        .on_click(|_, w, cx| actions::dispatch(w, cx, "panel.terminal"));
    let term = if crate::terminal::running_hidden(cx) {
        div()
            .relative()
            .flex_none()
            .child(term_btn)
            .child(
                div()
                    .id("mission.terminal.running")
                    .test_support()
                    .aria_label("Running in terminal")
                    .absolute()
                    .top(space::XS)
                    .right(space::XS)
                    .size(DOT)
                    .rounded_full()
                    .bg(Tone::Runs.color(cx)),
            )
            .into_any_element()
    } else {
        term_btn.into_any_element()
    };
    row()
        .id("mission.head")
        .test_support()
        .flex_none()
        .h(height::head())
        .when(!has_lights, |d| {
            d.pl(if top_left {
                space::MD
            } else {
                space::LG + space::XS
            })
        })
        .pr(space::MD)
        .children(lead)
        .children(top_left.then(show_menu))
        .children(back)
        .child(title)
        .when(!renames, |d| {
            d.children(repos.filter(|_| named || panel_shown))
                .children(shell.head.iter().cloned())
                .child(drag)
        })
        .child(marked(more, "mission.more"))
        .child(term)
        .child(marked(panel, "mission.panel.hide"))
        .children(controls)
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
    let Some(set) = set else {
        let names: Vec<_> = w.session_repos().iter().map(|r| r.name.as_str()).collect();
        return names.join(", ").into();
    };
    let names = set
        .members
        .iter()
        .map(|m| util::folder_name(w.name_of(&m.repo)));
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
        None => main_acts(),
    };
    let Some(chat) = shown_chat(cx) else {
        return menu;
    };
    let extra = chat::chat_items(&chat, cx);
    if !extra.is_empty() {
        menu = extra.into_iter().fold(menu.line(), Menu::item);
    }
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

/// What is done with all repositories.
fn main_acts() -> Menu {
    menu()
        .item(item("chat", "New chat").on_click(|_, cx| chat::new_session_chat(cx)))
        .item(item("repo", "New mission here").on_click(chat::new_mission_here))
        .line()
        .item(item("room", "Repositories").on_click(sessions::open_mission))
        .item(item("add-repositories", "Add repositories…").on_click(repos::open_add))
        .item(
            item("adopt", "Make a mission of worktrees…")
                .on_click(|window, cx| actions::dispatch(window, cx, "session.adopt")),
        )
}

/// The first of the panel's strip while the chat has no place beside it.
pub(super) fn back_to_chat() -> impl IntoElement {
    kit::controls::button("mission.toChat", "Back to the chat")
        .icon(Icon::Chat)
        .on_click(|_, w, cx| {
            dock::set_place(|place| place.fill = dock::Fill::Beside, w, cx);
            dock::focus_chat(w, cx);
        })
}

/// Gives the panel the whole page, and back.
pub(super) fn wide(cx: &App) -> impl IntoElement + use<> {
    let is_wide = dock::place(cx).fill != dock::Fill::Beside;
    let word = if is_wide { "Beside the chat" } else { "Wide" };
    icon_button("mission.panel.wide", Icon::Square, word)
        .picked(is_wide)
        .on_click(|_, w, cx| dock::toggle_fill(dock::Fill::Page, w, cx))
}
