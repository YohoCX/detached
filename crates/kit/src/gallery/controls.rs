use gpui_kit::IntoElement;

use super::{Cell, Section};
use crate::basis::Icon;
use crate::controls::*;

pub(super) const SECTIONS: &[Section] = &[
    Section {
        name: "Button",
        cells: &[
            Cell {
                state: "Main",
                draw: |_, _| button("b.main", "Start").main().into_any_element(),
            },
            Cell {
                state: "Plain",
                draw: |_, _| button("b.plain", "Open folder").into_any_element(),
            },
            Cell {
                state: "Quiet",
                draw: |_, _| button("b.quiet", "Later").quiet().into_any_element(),
            },
            Cell {
                state: "With an icon",
                draw: |_, _| {
                    button("b.icon", "New mission")
                        .icon(Icon::Plus)
                        .into_any_element()
                },
            },
            Cell {
                state: "Picked",
                draw: |_, _| {
                    button("b.picked", "Files")
                        .quiet()
                        .picked(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Main, busy",
                draw: |_, _| {
                    button("b.busy", "Pushing")
                        .main()
                        .busy(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Busy",
                draw: |_, _| {
                    button("b.busy2", "Pulling")
                        .icon(Icon::Pull)
                        .busy(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Main, off",
                draw: |_, _| {
                    button("b.off", "Merge")
                        .main()
                        .disabled(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Off, says why",
                draw: |_, _| {
                    button("b.off2", "Push")
                        .tip("Nothing to push")
                        .disabled(true)
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Icon button",
        cells: &[
            Cell {
                state: "Rest",
                draw: |_, _| icon_button("i.rest", Icon::Search, "Search").into_any_element(),
            },
            Cell {
                state: "Picked",
                draw: |_, _| {
                    icon_button("i.on", Icon::PanelRight, "Panel")
                        .picked(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Busy",
                draw: |_, _| {
                    icon_button("i.busy", Icon::Refresh, "Refresh")
                        .busy(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Off",
                draw: |_, _| {
                    icon_button("i.off", Icon::Trash, "Delete")
                        .disabled(true)
                        .into_any_element()
                },
            },
        ],
    },
];
