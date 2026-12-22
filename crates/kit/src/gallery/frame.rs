use gpui_kit::{App, Div, IntoElement, ParentElement, Styled};

use super::{Cell, Section};
use crate::basis::{body, column, raised};
use crate::frame::{buttons, split};
use crate::tokens::{height, sheet as width};

fn part(name: &'static str, cx: &App) -> Div {
    raised(cx).size_full().child(body(name))
}

pub const SECTIONS: &[Section] = &[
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
