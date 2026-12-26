use gpui_kit::{IntoElement, ParentElement, Styled};

use super::{Cell, Section};
use crate::basis::{body, column, heading, list, row, scroll, small};
use crate::controls::{button, popover};
use crate::patterns::{ask, choice, sheet};
use crate::tokens::{TIP, height, sheet as width};

pub const SECTIONS: &[Section] = &[
    Section {
        name: "Scroll",
        cells: &[
            Cell {
                state: "Text",
                draw: |_, _| {
                    let lines = (1..=8).map(|n| body(format!("Line {n} of eight")));
                    column()
                        .w(TIP)
                        .h(height::row() * 4.)
                        .child(scroll("lines", column().children(lines)))
                        .into_any_element()
                },
            },
            Cell {
                state: "Ten thousand rows",
                draw: |_, _| {
                    column()
                        .w(TIP)
                        .h(height::row() * 4.)
                        .child(list("rows", 10_000, |n, _, _| {
                            row().h(height::row()).child(small(format!("Row {n}")))
                        }))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Ask",
        cells: &[
            Cell {
                state: "To do something",
                draw: |_, _| {
                    column()
                        .w(width::USUAL)
                        .child(
                            ask("a.push", "Rewrite feat/billing on GitLab?")
                                .why("Two commits of a colleague are only there and would be lost.")
                                .exactly("git push --force-with-lease origin feat/billing")
                                .answer(button("yes", "Rewrite").main())
                                .answer(button("no", "Don't"))
                                .answer(button("say", "Tell it what to do").quiet()),
                        )
                        .into_any_element()
                },
            },
            Cell {
                state: "To choose",
                draw: |_, _| {
                    column()
                        .w(width::USUAL)
                        .child(
                            ask("a.keep", "How long do we keep the old invoices?")
                                .child(
                                    choice("week", "A week")
                                        .note("Enough to go back after the release")
                                        .digit(1)
                                        .picked(true),
                                )
                                .child(
                                    choice("year", "A year")
                                        .note("What the auditors ask for")
                                        .digit(2),
                                )
                                .answer(button("ok", "Answer").main()),
                        )
                        .into_any_element()
                },
            },
            Cell {
                state: "To choose several",
                draw: |_, _| {
                    column()
                        .w(width::USUAL)
                        .child(
                            ask("a.which", "Which checks run before the merge?")
                                .child(choice("unit", "Unit tests").many().picked(true))
                                .child(choice("lint", "Linter").many().picked(true))
                                .child(choice("load", "Load test").many()),
                        )
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Popover",
        cells: &[Cell {
            state: "At a button",
            draw: |_, _| {
                popover(button("po", "Review").opens(), |_, _| {
                    column()
                        .w(TIP)
                        .child(heading("Send three notes"))
                        .child(small("They go to the agent in one message.").wraps().dim())
                        .child(row().justify_end().child(button("po.send", "Send").main()))
                })
                .into_any_element()
            },
        }],
    },
    Section {
        name: "Sheet",
        cells: &[
            Cell {
                state: "With acts",
                draw: |_, _| {
                    sheet("s.acts", "Finish the mission", |_, _| {})
                        .child(body("The branch is merged, two worktrees are left.").wraps())
                        .act(button("back", "Cancel").quiet())
                        .act(button("done", "Finish").main())
                        .face()
                        .into_any_element()
                },
            },
            Cell {
                state: "To read",
                draw: |_, _| {
                    sheet("s.read", "What's new", |_, _| {})
                        .child(body("The window opens where it was left.").wraps())
                        .face()
                        .into_any_element()
                },
            },
        ],
    },
];
