use gpui_kit::{
    AnyElement, App, Div, InteractiveElement, IntoElement, ParentElement, Styled, Window,
    prelude::FluentBuilder,
};

use super::{Cell, Section};
use crate::basis::{Icon, body, column, raised, row, small, surface};
use crate::controls::{button, icon_button, search_button};
use crate::frame::{Chrome, bar, split, stretch};
use crate::tokens::{height, sheet as width, space, window as frame_width};

fn part(name: &'static str, cx: &App) -> Div {
    raised(cx).size_full().child(body(name))
}

fn line(id: &'static str, kind: Chrome, window: &Window, cx: &App) -> AnyElement {
    let menu = icon_button("menu", Icon::PanelLeft, "Hide the menu");
    let panel = icon_button("panel", Icon::PanelRight, "Hide the panel");
    let wide = window.viewport_size().width;
    let search = search_button("search", "Search or run a command", "shift shift", cx);
    let bar = bar()
        .on(kind)
        .lead(menu)
        .lead(small("Speed up search").strong())
        .when(wide >= frame_width::no_middle(), |bar| bar.middle(search))
        .trail(button("new", "New").icon(Icon::Edit).main())
        .trail(panel);
    surface(cx)
        .id(id)
        .w(wide * 0.66)
        .child(bar)
        .into_any_element()
}

pub const SECTIONS: &[Section] = &[
    Section {
        name: "The line over the window",
        cells: &[
            Cell {
                state: "macOS",
                draw: |window, cx| line("fr.mac", Chrome::Mac, window, cx),
            },
            Cell {
                state: "Linux and Windows",
                draw: |window, cx| line("fr.win", Chrome::Controls, window, cx),
            },
            Cell {
                state: "Tiled or full screen",
                draw: |window, cx| line("fr.tiled", Chrome::None, window, cx),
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
];
