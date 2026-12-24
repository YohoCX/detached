use gpui_kit::{AnyElement, IntoElement, ParentElement, Styled, div};

use super::{Cell, Section};
use crate::Tone;
use crate::basis::*;
use crate::controls::{State, counts, mark};
use crate::theme::colors;
use crate::tokens::{MARK, TIP, space};

const LONG: &str = "A line much longer than the place it was given, which has to end in dots";

fn worded(state: State) -> AnyElement {
    row()
        .gap(space::ROW)
        .child(mark(state))
        .child(small(state.word()))
        .into_any_element()
}

pub(super) const SECTIONS: &[Section] = &[
    Section {
        name: "Text",
        cells: &[
            Cell {
                state: "Title",
                draw: |_, _| title("What needs you").into_any_element(),
            },
            Cell {
                state: "Heading",
                draw: |_, _| heading("Changed files").into_any_element(),
            },
            Cell {
                state: "Body",
                draw: |_, _| body("The plan is ready").into_any_element(),
            },
            Cell {
                state: "Small",
                draw: |_, _| small("2 minutes ago").dim().into_any_element(),
            },
            Cell {
                state: "Tiny",
                draw: |_, _| tiny("12:40").dim().into_any_element(),
            },
            Cell {
                state: "Code",
                draw: |_, _| code("feat/billing-limits").into_any_element(),
            },
            Cell {
                state: "One line",
                draw: |_, _| column().w(TIP).child(body(LONG)).into_any_element(),
            },
            Cell {
                state: "Several lines",
                draw: |_, _| column().w(TIP).child(body(LONG).wraps()).into_any_element(),
            },
        ],
    },
    Section {
        name: "Mission",
        cells: &[
            Cell {
                state: "Waiting",
                draw: |_, _| worded(State::Waiting),
            },
            Cell {
                state: "Running",
                draw: |_, _| worded(State::Running),
            },
            Cell {
                state: "Ready",
                draw: |_, _| worded(State::Ready),
            },
            Cell {
                state: "Quiet",
                draw: |_, _| worded(State::Quiet),
            },
        ],
    },
    Section {
        name: "Counts",
        cells: &[
            Cell {
                state: "Beside a name",
                draw: |_, _| counts(3, 9).into_any_element(),
            },
            Cell {
                state: "Only added",
                draw: |_, _| counts(56, 0).into_any_element(),
            },
        ],
    },
    Section {
        name: "Signals",
        cells: &[
            Cell {
                state: "Waits",
                draw: |_, _| body("Needs you").tone(Tone::Waits).into_any_element(),
            },
            Cell {
                state: "Runs",
                draw: |_, _| body("Working").tone(Tone::Runs).into_any_element(),
            },
            Cell {
                state: "Good",
                draw: |_, _| body("Checks passed").tone(Tone::Good).into_any_element(),
            },
            Cell {
                state: "Bad",
                draw: |_, _| body("Build failed").tone(Tone::Bad).into_any_element(),
            },
            Cell {
                state: "Data",
                draw: |_, cx| {
                    let c = colors(cx);
                    row()
                        .gap(space::SM)
                        .children(
                            c.data
                                .into_iter()
                                .map(|color| div().size(MARK).rounded_full().bg(color)),
                        )
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Badge",
        cells: &[Cell {
            state: "Workspaces",
            draw: |_, _| {
                row()
                    .child(badge_of("Personal"))
                    .child(badge_of("Work"))
                    .child(badge_of("Open source"))
                    .child(badge_of("Staging"))
                    .into_any_element()
            },
        }],
    },
    Section {
        name: "Plugin's icon",
        cells: &[
            Cell {
                state: "Its own",
                draw: |_, _| {
                    let named = ["list-todo", "bug", "calendar", "cloud"].map(Icon::named);
                    row()
                        .children(named.into_iter().flatten())
                        .into_any_element()
                },
            },
            Cell {
                state: "None",
                draw: |_, cx| initial("Linear", cx).into_any_element(),
            },
        ],
    },
    Section {
        name: "Surfaces",
        cells: &[
            Cell {
                state: "Card",
                draw: |_, cx| {
                    raised(cx)
                        .w(TIP)
                        .child(body("On a page"))
                        .into_any_element()
                },
            },
            Cell {
                state: "Floats",
                draw: |_, cx| {
                    panel(cx)
                        .w(TIP)
                        .p(space::MD)
                        .child(body("Over everything"))
                        .into_any_element()
                },
            },
        ],
    },
];
