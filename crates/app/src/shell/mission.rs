//! The page of a mission: its chat and the panel beside it.

use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Bounds, InteractiveElement, IntoElement, MouseButton,
    ParentElement, Pixels, Role, StatefulInteractiveElement, Styled, Window, div,
    prelude::FluentBuilder, px,
};

use crate::dock;

/// The line between the chat and the panel, while it is dragged.
struct PanelGrip;

pub(super) fn body(window: &mut Window, cx: &mut App) -> AnyElement {
    let area = dock::area(window, cx);
    let bounds = window.use_keyed_state("mission.page.bounds", cx, |_, _| {
        Bounds::<Pixels>::default()
    });
    let at = *bounds.read(cx);
    let room = if at.size.width > px(0.) {
        at.size.width
    } else {
        window.viewport_size().width
    };
    let columns = dock::columns(room, cx);
    let beside = columns.chat && columns.panel.is_some();
    let chat = columns.chat.then(|| dock::chat(cx)).flatten().map(|tab| {
        div()
            .id("mission.chat")
            .test_support()
            .flex_1()
            .min_w_0()
            .h_full()
            .capture_any_mouse_down(|_, _, cx| dock::click_chat(cx))
            .child(tab)
    });
    let panel = columns.panel.map(|width| {
        div()
            .id("mission.panel.sheet")
            .test_support()
            .relative()
            .h_full()
            .min_w_0()
            .map(|d| {
                if beside {
                    d.flex_none().w(width)
                } else {
                    d.flex_1()
                }
            })
            .child(area)
            .when(beside, |d| d.child(grip()))
    });
    div()
        .id("mission.page")
        .test_support()
        .flex()
        .flex_1()
        .min_h_0()
        .min_w_0()
        .on_prepaint(move |now, window, cx| {
            if *bounds.read(cx) != now {
                bounds.update(cx, |at, _| *at = now);
                window.refresh();
            }
        })
        .on_drag_move::<PanelGrip>(|e, window, cx| {
            let width = e.bounds.right() - e.event.position.x;
            dock::set_place(|place| place.width = width.as_f32().max(320.), window, cx);
        })
        .children(chat)
        .children(panel)
        .into_any_element()
}

fn grip() -> impl IntoElement {
    div()
        .id("mission.panel.grip")
        .test_support()
        .role(Role::Splitter)
        .aria_label("Line between the chat and the panel")
        .absolute()
        .left(-ui::space::XS)
        .top_0()
        .bottom_0()
        .w(ui::space::MD)
        .cursor_col_resize()
        .on_drag(PanelGrip, |_, _, _, cx| cx.new(|_| gpui_kit::Empty))
        .on_mouse_down(MouseButton::Left, |e, window, cx| {
            if e.click_count == 2 {
                dock::set_place(|place| place.width = dock::PANEL, window, cx);
            }
        })
}
