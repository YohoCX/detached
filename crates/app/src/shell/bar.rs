//! The line over the window: the workspace and the mission at the left, the search in the middle, what
//! is opened from anywhere at the right.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, InteractiveElement, IntoElement, ParentElement, StatefulInteractiveElement,
    Styled, Window, div,
};
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, anchor, row, tiny};
use kit::controls::{Button, button, icon_button, search_button};
use kit::frame::{Bar, bar};
use kit::patterns::agent;
use kit::tokens::{DOT, space, width, window as size};

use super::menu::marked;
use super::{Shell, head};
use crate::dock::{can_hide_panel, columns};
use crate::{actions, keymap};

/// `menu`: whether the menu is in sight; `mission`, when its page is open: whether its panel can
/// toggle and is in sight.
pub(super) fn line(
    shell: &Shell,
    menu: bool,
    mission: Option<Option<bool>>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Bar {
    let roomy = kit::frame::inner_width(window) >= size::no_middle();
    let named = |id, name, icon, says| match roomy {
        true => button(id, name).icon(icon).tip(says),
        false => icon_button(id, icon, says),
    };
    let new = does(
        named("menu.new", "New", Icon::Edit, "New mission").main(),
        "mission.new",
    );
    let search = "search.everywhere";
    let line = bar().lead(menu_button(menu)).lead(workspace(cx));
    let line = match mission {
        Some(_) => line.lead(head::head(shell, cx)),
        None => line,
    };
    let line = match roomy {
        true => {
            let chord = keymap::keys_for(search, cx);
            let field = search_button("menu.search", "Search or run a command", &chord, cx);
            line.middle(marked(does(field, search), "menu.search"))
        }
        false => {
            let find = icon_button("menu.search", Icon::Search, "Search or run a command");
            line.trail(marked(does(find, search), "menu.search"))
        }
    };
    let line = line.trail(marked(new, "menu.new"));
    let Some(panel) = mission else {
        return line;
    };
    let terminal = named("mission.terminal", "Terminal", Icon::Terminal, "Terminal")
        .toggles(crate::terminal::is_open(cx));
    let line = line.trail(running(does(terminal, "panel.terminal"), cx));
    match panel {
        Some(shown) => line.trail(marked(panel_button(shown), "mission.panel.hide")),
        None => line,
    }
}

fn does(button: Button, act: &'static str) -> Button {
    button.on_click(move |_, w, cx| actions::dispatch(w, cx, act))
}

fn menu_button(shown: bool) -> Button {
    let (id, says) = match shown {
        true => ("menu.hide", "Hide the menu"),
        false => ("menu.show", "Show the menu"),
    };
    does(icon_button(id, Icon::PanelLeft, says), "panel.sessions")
}

fn workspace(cx: &App) -> impl IntoElement + use<> {
    let name = Workspace::get(cx).name(cx).unwrap_or("Workspaces");
    let letter: String = name.chars().take(1).flat_map(char::to_uppercase).collect();
    let c = kit::colors(cx);
    let logo = row()
        .flex_none()
        .justify_center()
        .size(space::LG + space::XS)
        .rounded(space::ICON)
        .bg(c.pri)
        .text_color(c.onpri)
        .child(tiny(letter).strong());
    let choose = agent("workspaces", name.to_owned(), "")
        .on_click(|_, w, cx| actions::dispatch(w, cx, "workspace.switch"));
    row().gap(space::XS).child(logo).child(
        div()
            .relative()
            .flex()
            .min_w_0()
            .max_w(width::tag())
            .child(choose)
            .child(anchor("workspaces")),
    )
}

/// `button` with a dot while something runs in a terminal out of sight.
fn running(button: Button, cx: &App) -> impl IntoElement + use<> {
    let dot = crate::terminal::running_hidden(cx).then(|| {
        div()
            .id("mission.terminal.running")
            .test_support()
            .aria_label("Running in terminal")
            .absolute()
            .top(space::XS)
            .right(space::XS)
            .size(DOT)
            .rounded_full()
            .bg(Tone::Runs.color(cx))
    });
    div().relative().flex_none().child(button).children(dot)
}

fn panel_button(shown: bool) -> Button {
    let says = match shown {
        true => "Hide the panel",
        false => "Show the panel",
    };
    let button = icon_button("mission.panel.hide", Icon::PanelRight, says).plain();
    does(button, "panel.rightRail")
}

/// Whether the panel of the open mission is in sight; none when there is no chat to show instead.
pub(super) fn panel_toggle(window: &Window, cx: &App) -> Option<bool> {
    can_hide_panel(cx).then(|| {
        let room = super::mission::room(super::menu_beside(window, cx), window, cx);
        columns(room, cx).panel.is_some()
    })
}
