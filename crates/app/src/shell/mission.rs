//! The page of a mission: its chat with the head over it, and the panel beside it.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, InteractiveElement, IntoElement, ParentElement, Pixels, Styled,
    Window, div,
};
use kernel::workspace::Workspace;
use kit::basis::{column, divider, row};
use kit::tokens::{HAIR, space, window as size};

use super::{Shell, head};
use crate::dock::{self, columns};

/// The parts of the page the window lays out.
pub(super) struct Parts {
    pub page: AnyElement,
    pub panel: Option<(AnyElement, Pixels)>,
}

/// How wide the page is beside the menu.
pub(super) fn room(menu: bool, window: &Window) -> Pixels {
    let left = if menu { size::rail() } else { space::SM };
    window.viewport_size().width - left - space::SM - HAIR * 2.
}

pub(super) fn parts(
    shell: &Shell,
    menu: bool,
    band: Option<AnyElement>,
    window: &mut Window,
    cx: &mut Context<Shell>,
) -> Parts {
    let area = dock::area(window, cx);
    let cols = columns(room(menu, window), cx);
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
    let head = (cols.chat || chat.is_none()).then(|| {
        head::head(
            shell,
            cols.panel.is_some(),
            (!menu, !has_beside),
            window,
            cx,
        )
    });
    let chat = chat.filter(|_| cols.chat).map(|chat| {
        div()
            .id("mission.chat")
            .test_support()
            .flex_1()
            .min_h_0()
            .capture_any_mouse_down(|_, _, cx| dock::click_chat(cx))
            .child(chat)
    });
    let (inside, beside) = if alone { (tools, None) } else { (None, tools) };
    let page = column()
        .id("mission.page")
        .test_support()
        .size_full()
        .gap_0()
        .children(head)
        .children(band)
        .children(chat)
        .children(inside.map(|tools| div().flex_1().min_h_0().child(tools)));
    Parts {
        page: page.into_any_element(),
        panel: beside.map(|tools| tools.into_any_element()).zip(cols.panel),
    }
}

pub(super) fn resize(to: Pixels, window: &mut Window, cx: &mut App) {
    dock::set_place(|place| place.width = to.as_f32(), window, cx);
}

/// Which window corners the panel's top tab strip touches: `(top_left, top_right)`.
pub(super) fn panel_corners(window: &Window, cx: &App) -> (bool, bool) {
    let beside = super::menu_beside(window, cx);
    let cols = columns(room(beside, window), cx);
    if dock::chat(cx).is_none() || cols.panel.is_none() {
        return (false, false);
    }
    (!cols.chat && !beside, true)
}

/// Whether the panel stands without the chat although there is one.
pub(super) fn chat_is_behind(window: &Window, cx: &App) -> bool {
    dock::chat(cx).is_some() && !columns(room(super::menu_beside(window, cx), window), cx).chat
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
