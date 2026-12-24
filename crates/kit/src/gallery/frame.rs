use gpui_kit::{
    AnyElement, App, Div, ElementId, IntoElement, ParentElement, Styled, Window, div,
    prelude::FluentBuilder,
};

use super::{Cell, Section};
use crate::basis::{Icon, body, column, divider, raised, row, small, surface};
use crate::controls::icon_button;
use crate::frame::{Chrome, buttons, grab, lights_for, split, stretch, window_buttons_for};
use crate::tokens::{HAIR, height, sheet as width, space};

fn part(name: &'static str, cx: &App) -> Div {
    raised(cx).size_full().child(body(name))
}

fn header_line(
    id: &'static str,
    kind: Chrome,
    title: &'static str,
    (top_left, top_right): (bool, bool),
    window: &mut Window,
    cx: &mut App,
) -> Div {
    let id = ElementId::from(id);
    let lead = top_left
        .then(|| lights_for((id.clone(), "lights"), kind, window, cx))
        .flatten();
    let has_lights = lead.is_some();
    let trail = top_right
        .then(|| window_buttons_for(kind, window, cx))
        .flatten();
    let menu =
        top_left.then(|| icon_button((id.clone(), "menu"), Icon::PanelLeft, "Show the menu"));
    row()
        .flex_none()
        .w_full()
        .h(height::head())
        .when(!has_lights, |d| d.pl(space::MD))
        .pr(space::MD)
        .children(lead)
        .children(menu)
        .child(div().flex_none().child(small(title).strong()))
        .child(grab((id, "grab"), window, cx).flex_1().h_full())
        .children(trail)
}

fn single_pane(id: &'static str, kind: Chrome, window: &mut Window, cx: &mut App) -> AnyElement {
    let head = header_line(id, kind, "Speed up search", (true, true), window, cx);
    surface(cx)
        .w(width::FIND)
        .h(height::head() * 2.)
        .child(head)
        .child(divider(cx))
        .child(
            div()
                .flex_1()
                .px(space::MD)
                .py(space::SM)
                .child(small("Chat").dim()),
        )
        .into_any_element()
}

pub const SECTIONS: &[Section] = &[
    Section {
        name: "Frame",
        cells: &[
            Cell {
                state: "macOS, menu closed",
                draw: |window, cx| single_pane("fr.mac", Chrome::Mac, window, cx),
            },
            Cell {
                state: "Linux and Windows",
                draw: |window, cx| single_pane("fr.win", Chrome::Controls, window, cx),
            },
            Cell {
                state: "Tiled or full screen",
                draw: |window, cx| single_pane("fr.tiled", Chrome::None, window, cx),
            },
            Cell {
                state: "With panel",
                draw: |window, cx| {
                    let left = column()
                        .flex_1()
                        .h_full()
                        .gap_0()
                        .child(header_line(
                            "fr.panel.page",
                            Chrome::Controls,
                            "Chat",
                            (true, false),
                            window,
                            cx,
                        ))
                        .child(divider(cx));
                    let right = column()
                        .flex_1()
                        .h_full()
                        .gap_0()
                        .border_l(HAIR)
                        .border_color(crate::theme::colors(cx).line)
                        .child(header_line(
                            "fr.panel.side",
                            Chrome::Controls,
                            "Mission",
                            (false, true),
                            window,
                            cx,
                        ))
                        .child(divider(cx));
                    surface(cx)
                        .w(width::FIND)
                        .h(height::head() * 2.)
                        .child(row().size_full().gap_0().child(left).child(right))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Split",
        cells: &[
            Cell {
                state: "Beside",
                draw: |_, cx| {
                    let (chat, tool) = (part("Chat", cx), part("Changes", cx));
                    column()
                        .w(width::USUAL)
                        .h(height::row() * 4.)
                        .child(split(
                            "beside",
                            height::row() * 6.,
                            chat,
                            tool,
                            |_, _, _| {},
                        ))
                        .into_any_element()
                },
            },
            Cell {
                state: "Below",
                draw: |_, cx| {
                    let (tool, second) = (part("Changes", cx), part("Terminal", cx));
                    column()
                        .w(width::USUAL)
                        .h(height::row() * 5.)
                        .child(
                            split("under", height::row() * 2., tool, second, |_, _, _| {}).below(),
                        )
                        .into_any_element()
                },
            },
            Cell {
                state: "One of a row",
                draw: |_, cx| {
                    let part = part("To Do", cx);
                    row()
                        .h(height::row() * 4.)
                        .pr(space::MD)
                        .child(stretch("one", height::row() * 6., part, |_, _, _| {}))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Window buttons",
        cells: &[Cell {
            state: "Linux and Windows",
            draw: |window, cx| buttons(window, cx).into_any_element(),
        }],
    },
];
