use std::time::Duration;

use gpui_kit::{AnyElement, App, Entity, IntoElement, ParentElement, Styled, Window};

use super::{Cell, Section};
use crate::basis::{Icon, column};
use crate::controls::*;
use crate::tokens::TIP;

/// A field with `value` in it, in a place of the usual width.
fn one(
    id: &'static str,
    hint: &'static str,
    value: &'static str,
    window: &mut Window,
    cx: &mut App,
    dress: impl FnOnce(Entity<FieldState>, &mut App) -> AnyElement,
) -> AnyElement {
    let state = window.use_keyed_state(id, cx, |window, cx| {
        FieldState::new(window, cx)
            .placeholder(hint)
            .default_value(value)
    });
    column().w(TIP).child(dress(state, cx)).into_any_element()
}

fn glides(id: &'static str, ms: u64, window: &mut Window, cx: &mut App) -> AnyElement {
    one(id, "Type here", "", window, cx, |state, _| {
        field(id, &state, "Type here")
            .glide(Duration::from_millis(ms))
            .into_any_element()
    })
}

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
                state: "Search",
                draw: |_, cx| {
                    search_button("b.search", "Search or run a command", "shift shift", cx)
                        .into_any_element()
                },
            },
            Cell {
                state: "Harmful",
                draw: |_, _| {
                    button("b.bad", "Delete")
                        .bad()
                        .icon(Icon::Trash)
                        .into_any_element()
                },
            },
            Cell {
                state: "Opens a menu",
                draw: |_, _| button("b.opens", "main").opens().into_any_element(),
            },
            Cell {
                state: "With a fainter word",
                draw: |_, _| {
                    (button("b.aside", "main").icon(Icon::Branch).opens())
                        .quiet()
                        .aside("↑1")
                        .into_any_element()
                },
            },
            Cell {
                state: "Split",
                draw: |_, _| {
                    split_button(
                        button("b.split", "Merge").main().icon(Icon::Merge),
                        "How to merge",
                        |_| menu().item(item("squash", "Squash and merge")),
                    )
                    .into_any_element()
                },
            },
            Cell {
                state: "Split, ordinary",
                draw: |_, _| {
                    split_button(
                        button("b.split2", "Fetch").icon(Icon::Refresh),
                        "More",
                        |_| menu().item(item("prune", "Fetch and prune")),
                    )
                    .into_any_element()
                },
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
                state: "With an edge",
                draw: |_, _| {
                    icon_button("i.plain", Icon::Edit, "New mission")
                        .plain()
                        .into_any_element()
                },
            },
            Cell {
                state: "In a row",
                draw: |_, cx| {
                    row_button("i.row", Icon::Plus, "Keep in the menu", |_, _| {}, cx)
                        .into_any_element()
                },
            },
            Cell {
                state: "Sends",
                draw: |_, _| send("i.send", "Send").into_any_element(),
            },
            Cell {
                state: "Sends, off",
                draw: |_, _| send("i.sendoff", "Send").disabled(true).into_any_element(),
            },
            Cell {
                state: "Stops",
                draw: |_, _| stop("i.stop", "Stop").into_any_element(),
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
    Section {
        name: "Field",
        cells: &[
            Cell {
                state: "Empty",
                draw: |w, cx| {
                    one("f.empty", "Name of the branch", "", w, cx, |s, _| {
                        field("f.empty", &s, "Branch").into_any_element()
                    })
                },
            },
            Cell {
                state: "Filled",
                draw: |w, cx| {
                    one(
                        "f.full",
                        "Name of the branch",
                        "feat/billing",
                        w,
                        cx,
                        |s, _| {
                            field("f.full", &s, "Branch")
                                .lead(Icon::Branch)
                                .into_any_element()
                        },
                    )
                },
            },
            Cell {
                state: "Wrong",
                draw: |w, cx| {
                    one(
                        "f.bad",
                        "Name of the branch",
                        "feat billing",
                        w,
                        cx,
                        |s, _| {
                            field("f.bad", &s, "Branch")
                                .fault(Some("A branch name has no spaces"))
                                .into_any_element()
                        },
                    )
                },
            },
            Cell {
                state: "Off",
                draw: |w, cx| {
                    one("f.off", "Name of the branch", "main", w, cx, |s, _| {
                        field("f.off", &s, "Branch")
                            .disabled(true)
                            .into_any_element()
                    })
                },
            },
            Cell {
                state: "Search",
                draw: |w, cx| {
                    one("f.search", "Find a file", "", w, cx, |s, cx| {
                        search("f.search", &s, "Find a file", cx).into_any_element()
                    })
                },
            },
            Cell {
                state: "Search, typed",
                draw: |w, cx| {
                    one("f.typed", "Find a file", "retry", w, cx, |s, cx| {
                        search("f.typed", &s, "Find a file", cx).into_any_element()
                    })
                },
            },
            Cell {
                state: "Area",
                draw: |w, cx| {
                    let state = w.use_keyed_state("f.area", cx, |w, cx| {
                        AreaState::new(w, cx).auto_grow(2, 6).default_value("Move invoices to the new API and keep the old one for a week.\nTests first.")
                    });
                    column()
                        .w(TIP)
                        .child(field("f.area", &state, "Task"))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Chip",
        cells: &[
            Cell {
                state: "A value",
                draw: |_, _| {
                    chip("chip.value", "https://api.dev.example.com", Holds::Value)
                        .tip("host\nhttps://api.dev.example.com\nIn this file")
                        .into_any_element()
                },
            },
            Cell {
                state: "A secret",
                draw: |_, _| chip("chip.secret", "client_secret", Holds::Secret).into_any_element(),
            },
            Cell {
                state: "Made by a run",
                draw: |_, _| chip("chip.made", "auth", Holds::Made).into_any_element(),
            },
            Cell {
                state: "No value",
                draw: |_, _| chip("chip.none", "client_id", Holds::Nothing).into_any_element(),
            },
        ],
    },
    Section {
        name: "Caret",
        cells: &[
            Cell {
                state: "60 ms",
                draw: |w, cx| glides("c.60", 60, w, cx),
            },
            Cell {
                state: "90 ms, ours",
                draw: |w, cx| glides("c.90", 90, w, cx),
            },
            Cell {
                state: "120 ms",
                draw: |w, cx| glides("c.120", 120, w, cx),
            },
        ],
    },
];
