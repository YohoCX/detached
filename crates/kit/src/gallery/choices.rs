use gpui_kit::{App, IntoElement, ParentElement, Styled, div};

use super::{Cell, Section};
use crate::Tone;
use crate::basis::{Icon, column, row};
use crate::controls::*;
use crate::patterns::{node, tree};
use crate::tokens::{height, space, window};

pub(super) const SECTIONS: &[Section] = &[
    Section {
        name: "Toggle",
        cells: &[
            Cell {
                state: "On",
                draw: |_, _| toggle("t.on", "Play a sound").on(true).into_any_element(),
            },
            Cell {
                state: "Off",
                draw: |_, _| toggle("t.off", "Keep awake").into_any_element(),
            },
            Cell {
                state: "Cannot be changed",
                draw: |_, _| {
                    toggle("t.set", "Share usage")
                        .on(true)
                        .disabled(true)
                        .tip("Set by your organization")
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Checkbox",
        cells: &[
            Cell {
                state: "Checked",
                draw: |_, _| {
                    checkbox("c.on", "Unit tests")
                        .checked(true)
                        .into_any_element()
                },
            },
            Cell {
                state: "Not checked",
                draw: |_, _| checkbox("c.off", "Load test").into_any_element(),
            },
            Cell {
                state: "Some of it",
                draw: |_, _| {
                    checkbox("c.partly", "All checks")
                        .partly()
                        .into_any_element()
                },
            },
            Cell {
                state: "Cannot be changed",
                draw: |_, _| {
                    checkbox("c.set", "Linter")
                        .checked(true)
                        .disabled(true)
                        .tip("The repository asks for it")
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Segmented",
        cells: &[
            Cell {
                state: "One of a few",
                draw: |_, _| {
                    segmented("s.view", "View", ["Split", "Unified", "File"])
                        .picked(1)
                        .into_any_element()
                },
            },
            Cell {
                state: "Cannot be changed",
                draw: |_, _| {
                    segmented("s.off", "Mode", ["Plan", "Work"])
                        .disabled(true)
                        .tip("The turn is running")
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Select",
        cells: &[
            Cell {
                state: "Chosen",
                draw: |_, _| {
                    select("sel.on", "Effort", ["Low", "Medium", "High"])
                        .picked(Some(1))
                        .into_any_element()
                },
            },
            Cell {
                state: "Nothing chosen",
                draw: |_, _| select("sel.none", "Choose a branch", ["main"]).into_any_element(),
            },
            Cell {
                state: "Cannot be changed",
                draw: |_, _| {
                    select("sel.off", "Model", ["Large"])
                        .picked(Some(0))
                        .disabled(true)
                        .tip("The turn is running")
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Tag",
        cells: &[
            Cell {
                state: "Plain",
                draw: |_, _| tag("main").into_any_element(),
            },
            Cell {
                state: "With a tone",
                draw: |_, _| {
                    row()
                        .child(tag("Waits").tone(Tone::Waits))
                        .child(tag("Running").tone(Tone::Runs))
                        .child(tag("Passed").tone(Tone::Good))
                        .child(tag("Failed").tone(Tone::Bad))
                        .into_any_element()
                },
            },
            Cell {
                state: "Cut off",
                draw: |_, _| tag("feat/billing-old-invoices-export").into_any_element(),
            },
        ],
    },
    Section {
        name: "Dot",
        cells: &[
            Cell {
                state: "With its word",
                draw: |_, _| {
                    row()
                        .gap(space::LG)
                        .child(dot(Tone::Waits, "Waits for you").worded())
                        .child(dot(Tone::Runs, "Works").worded())
                        .child(dot(Tone::Good, "Done").worded())
                        .child(dot(Tone::Bad, "Failed").worded())
                        .child(dot(Tone::Dim, "Quiet").worded())
                        .into_any_element()
                },
            },
            Cell {
                state: "Alone",
                draw: |_, _| {
                    row()
                        .child(dot(Tone::Waits, "Waits for an answer"))
                        .child(dot(Tone::Runs, "Runs the tests"))
                        .child(dot(Tone::Good, "Merged"))
                        .child(dot(Tone::Bad, "Broke"))
                        .child(dot(Tone::Dim, "Sleeps"))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Keys",
        cells: &[Cell {
            state: "Chords",
            draw: |_, _| {
                row()
                    .gap(space::LG)
                    .child(keys("secondary-k"))
                    .child(keys("secondary-shift-enter"))
                    .child(keys("escape"))
                    .into_any_element()
            },
        }],
    },
    Section {
        name: "Menu",
        cells: &[
            Cell {
                state: "What can be closed",
                draw: |_, _| {
                    menu_button(icon_button("m.open", Icon::More, "2 more tabs"), |_| {
                        menu()
                            .item(item("main", "main.rs").on_close(|_, _| {}))
                            .item(item("lib", "lib.rs").on_close(|_, _| {}))
                    })
                    .into_any_element()
                },
            },
            Cell {
                state: "Under a button",
                draw: |_, _| {
                    menu_button(button("m.more", "More").icon(Icon::More), |_| {
                        menu()
                            .item(item("rename", "Rename").icon(Icon::Edit))
                            .item(
                                item("move", "Move to").inside((1..=20).fold(menu(), |m, n| {
                                    m.item(item(("room", n as usize), format!("Room {n}")))
                                })),
                            )
                            .item(item("delete", "Delete").icon(Icon::Trash).danger())
                    })
                    .into_any_element()
                },
            },
            Cell {
                state: "Of a line in a list, by right click or the menu key",
                draw: |_, _| {
                    let lines = |n, _: &mut App| node(["notes.md", "plan.md", "report.md"][n]);
                    let lines = tree("m.lines", "Files", 3, lines).picked(Some(1));
                    let make = |_, _: &mut App| {
                        menu()
                            .item(item("m.open", "Open"))
                            .item(item("m.copy", "Copy path"))
                    };
                    div()
                        .w(window::rail())
                        .child(lines.menu(make))
                        .into_any_element()
                },
            },
            Cell {
                state: "Four rows",
                draw: |_, cx| {
                    menu()
                        .item(item("m.cut", "Cut"))
                        .item(item("m.copy", "Copy"))
                        .item(item("m.paste", "Paste"))
                        .item(item("m.del", "Delete").danger())
                        .face(1, cx)
                        .into_any_element()
                },
            },
            Cell {
                state: "With about",
                draw: |_, cx| {
                    menu()
                        .item(
                            item("m.auto", "On its own")
                                .about("asks only before what is dangerous")
                                .checked(true),
                        )
                        .item(
                            item("m.ask", "Step by step")
                                .about("asks before each change and command")
                                .checked(false),
                        )
                        .line()
                        .item(
                            item("m.edits", "Edits by itself")
                                .about("asks before commands")
                                .checked(false),
                        )
                        .item(
                            item("m.plan", "Plans first")
                                .about("shows a plan, changes nothing until you agree")
                                .checked(false),
                        )
                        .face(0, cx)
                        .into_any_element()
                },
            },
            Cell {
                state: "Long",
                draw: |_, cx| {
                    (1..=25)
                        .fold(menu(), |m, n| {
                            m.item(item(("m.long", n as usize), format!("Model {n}")))
                        })
                        .face(2, cx)
                        .max_h(height::menu())
                        .into_any_element()
                },
            },
            Cell {
                state: "Of a chat",
                draw: |_, cx| {
                    menu()
                        .item(
                            item("m.new", "New chat")
                                .icon(Icon::Plus)
                                .keys("secondary-n"),
                        )
                        .item(item("m.rename", "Rename").icon(Icon::Edit))
                        .item(item("m.move", "Move to").icon(Icon::Folder).inside(menu()))
                        .line()
                        .item(
                            item("m.archive", "Archive")
                                .icon(Icon::Archive)
                                .disabled(true)
                                .tip("It is still working"),
                        )
                        .item(item("m.delete", "Delete").icon(Icon::Trash).danger())
                        .face(1, cx)
                        .into_any_element()
                },
            },
            Cell {
                state: "With groups and checks",
                draw: |_, cx| {
                    column()
                        .child(
                            menu()
                                .group("Show")
                                .item(item("m.done", "Done").checked(true))
                                .item(item("m.stuck", "Stuck").checked(false))
                                .group("Order")
                                .item(item("m.new-first", "New first").checked(true))
                                .item(item("m.by-name", "By name").checked(false))
                                .face(1, cx),
                        )
                        .into_any_element()
                },
            },
        ],
    },
];
