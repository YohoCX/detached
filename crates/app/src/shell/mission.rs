//! The page of a mission: its chat and the panel beside it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Styled,
    Window, div, prelude::FluentBuilder, relative,
};
use kernel::workspace::Workspace;
use kit::basis::{column, divider, row};
use kit::frame::{Over, split};
use kit::theme::colors;
use kit::tokens::{HAIR, space};

use super::{Shell, terminal_strip};
use crate::dock::{
    self, bring_panel, columns, place, shrink_terminal, terminal_expanded, terminal_focused,
};
use crate::sizes;

const TERMINAL_HEIGHT: &str = "size.terminal.height";

/// The parts of the page the window lays out.
pub(super) struct Parts {
    pub page: AnyElement,
    pub over: Over,
    pub panel: Option<(AnyElement, Pixels)>,
}

/// How wide the page is beside the menu.
pub(super) fn room(menu: bool, window: &Window, cx: &App) -> Pixels {
    let left = if menu {
        sizes::menu(window, cx)
    } else {
        space::SM
    };
    kit::frame::inner_width(window) - left - space::SM - HAIR * 2.
}

pub(super) fn parts(
    shell: &Shell,
    menu: bool,
    band: Option<AnyElement>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Parts {
    let area = dock::area(window, cx);
    if place(cx).awaited {
        crate::sessions::await_first(bring_panel, window, cx);
    }
    let room = room(menu, window, cx);
    let cols = columns(room, cx);
    let chat = dock::chat(cx);
    let tools = cols.panel.is_some().then(|| {
        column()
            .id("mission.panel.sheet")
            .test_support()
            .size_full()
            .gap_0()
            .child(div().flex_1().min_h_0().child(area))
            .children(shell.foot_of_panel(cx))
    });
    let alone = !cols.chat;
    let has_beside = !alone && cols.panel.is_some();
    // What takes the whole page comes out from under the strip.
    if alone && tools.is_some() && (chat.is_some() || !terminal_focused(cx)) {
        shrink_terminal(cx);
    }
    let expanded = terminal_expanded(cx);
    let chat_el = chat.filter(|_| cols.chat).map(|chat| {
        div()
            .id("mission.chat")
            .test_support()
            .map(|d| if expanded { d.flex_none() } else { d.flex_1() })
            .min_h_0()
            .capture_any_mouse_down(|_, _, cx| dock::click_chat(cx))
            .child(chat)
    });
    let comes = (cols.chat && dock::chat_comes(cx)).then(|| {
        let w = Workspace::get(cx);
        let scope = w.scope().id();
        let ready = !scope.is_local() || kernel::chat::indexed(cx);
        let words = match ready && crate::chat::chats_of(scope, w.session_id(), cx).is_empty() {
            true => kit::patterns::empty("No chat open.").button(
                kit::controls::button("mission.newChat", "New chat")
                    .on_click(|_, _, cx| crate::chat::new_session_chat(cx)),
            ),
            false => kit::patterns::empty("Opening the chat…"),
        };
        div().flex_1().min_h_0().child(words).into_any_element()
    });
    let chat_el = chat_el.map(IntoElement::into_any_element).or(comes);
    let (inside, beside) = if alone { (tools, None) } else { (None, tools) };
    let taken = cols.panel.filter(|_| has_beside).unwrap_or_default();
    let term = terminal_strip::strip(room - taken, window, cx);
    let center = center_body(chat_el, inside, term, expanded, cx);
    let page = column()
        .id("mission.page")
        .test_support()
        .size_full()
        .gap_0()
        .children(band)
        .child(center);
    Parts {
        page: page.into_any_element(),
        over: if alone { Over::Panel } else { Over::Chat },
        panel: beside.map(|tools| tools.into_any_element()).zip(cols.panel),
    }
}

fn center_body(
    chat: Option<impl IntoElement>,
    inside: Option<impl IntoElement>,
    term: Option<AnyElement>,
    expanded: bool,
    cx: &App,
) -> AnyElement {
    let Some(strip) = term else {
        return column()
            .flex_1()
            .min_h_0()
            .gap_0()
            .children(chat)
            .children(inside.map(|tools| div().flex_1().min_h_0().child(tools)))
            .into_any_element();
    };
    if expanded {
        return column()
            .flex_1()
            .min_h_0()
            .gap_0()
            .children(chat)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_t(HAIR)
                    .border_color(colors(cx).line)
                    .child(strip),
            )
            .into_any_element();
    }
    let upper = match (chat, inside) {
        (Some(chat), _) => chat.into_any_element(),
        (None, Some(tools)) => div().size_full().min_h_0().child(tools).into_any_element(),
        (None, None) => return div().flex_1().min_h_0().child(strip).into_any_element(),
    };
    let height = sizes::size(TERMINAL_HEIGHT, relative(1. / 3.), cx);
    div()
        .flex_1()
        .min_h_0()
        .child(
            split(
                "terminal.split",
                height,
                upper,
                strip,
                sizes::keep(TERMINAL_HEIGHT),
            )
            .below(),
        )
        .into_any_element()
}

/// Whether the panel stands without the chat although there is one.
pub(super) fn chat_is_behind(window: &Window, cx: &App) -> bool {
    dock::chat(cx).is_some() && !columns(room(super::menu_beside(window, cx), window, cx), cx).chat
}

impl Shell {
    /// The branch, the merge request and the checks of the mission.
    fn foot_of_panel(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let w = Workspace::get(cx);
        (!w.session_repos().is_empty() && !w.session_tab_only()).then(|| {
            column().flex_none().gap_0().child(divider(cx)).child(
                row()
                    .id("mission.foot")
                    .test_support()
                    .relative()
                    .p(space::SM)
                    .overflow_hidden()
                    .child(kit::basis::anchor("mission.foot"))
                    .children(self.branches.iter().cloned())
                    .child(div().flex_1())
                    .children(self.center.iter().cloned())
                    .children(self.right.iter().cloned()),
            )
        })
    }
}
