use gpui_kit::{IntoElement, ParentElement, Styled};

use super::{Cell, Section};
use crate::Tone;
use crate::basis::*;
use crate::tokens::{TIP, space};

const LONG: &str = "A line much longer than the place it was given, which has to end in dots";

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
                        .child(body("On a sheet"))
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
