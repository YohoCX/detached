use gpui_kit::{
    AnyElement, App, Entity, IntoElement, ParentElement, Styled, UniformListScrollHandle, Window,
    div,
};

use super::{Cell, Section};
use crate::Tone;
use crate::basis::{Icon, On, body, code, column, small, surface, tiny};
use crate::controls::{
    Dot, FieldState, State, button, counts, dot, field, icon_button, mark, segmented, tag, toggle,
};
use crate::patterns::*;
use crate::theme::{theme, within};
use crate::tokens::{TIP, height, sheet as width, space, width as size, window};

fn usual(inner: impl IntoElement) -> AnyElement {
    column().w(TIP).child(inner).into_any_element()
}

fn wide(inner: impl IntoElement) -> AnyElement {
    column().w(width::USUAL).child(inner).into_any_element()
}

/// A place of a few rows, for what scrolls in it.
fn low(inner: impl IntoElement) -> AnyElement {
    wide(column().h(height::row() * 6.).child(inner))
}

fn find(
    id: &'static str,
    value: &'static str,
    window: &mut Window,
    cx: &mut App,
) -> Entity<FieldState> {
    window.use_keyed_state(id, cx, |window, cx| {
        FieldState::new(window, cx)
            .placeholder("Find or do")
            .default_value(value)
    })
}

fn works() -> Dot {
    dot(Tone::Runs, "Works")
}

const MODELS: [(&str, &str, &str); 4] = [
    ("Large", "1,284,000", "$31.20"),
    ("Middle", "912,400", "$8.05"),
    ("Fast", "640,150", "$6.74"),
    ("Small", "88,020", "$0.21"),
];

pub(super) const SECTIONS: &[Section] = &[
    Section {
        name: "List row",
        cells: &[
            Cell {
                state: "Plain",
                draw: |_, _| usual(list_row("r.plain", "Old invoices").on_click(|_, _, _| {})),
            },
            Cell {
                state: "With status beside",
                draw: |_, _| {
                    usual(
                        list_row("r.beside", "Search finds words")
                            .beside("Running cargo test")
                            .leading(works())
                            .aside("2m")
                            .on_click(|_, _, _| {}),
                    )
                },
            },
            Cell {
                state: "With a long aside",
                draw: |_, _| {
                    usual(
                        list_row("r.aside", "Export the invoices")
                            .aside("Writes every invoice of the last year to one file")
                            .on_click(|_, _, _| {}),
                    )
                },
            },
            Cell {
                state: "With more at its end than there is room for",
                draw: |_, _| {
                    let branch = || tiny("feature/customer-notification-preferences");
                    usual(
                        column()
                            .gap_0()
                            .child(list_row("r.ends", "customer-notifications").trailing(branch()))
                            .child(list_row("r.facts", "customer-notifications").facts(branch()))
                            .child(
                                list_row("r.both", "customer-notifications")
                                    .aside("feature/customer-notification-preferences")
                                    .trailing(button("r.open", "Open").quiet()),
                            ),
                    )
                },
            },
            Cell {
                state: "With all it can have",
                draw: |_, _| {
                    usual(
                        list_row("r.all", "Keep old invoices for a year")
                            .under("Runs the tests")
                            .leading(works())
                            .trailing(tiny("4 min").dim())
                            .action(icon_button("r.stop", Icon::Stop, "Stop"))
                            .action(icon_button("r.more", Icon::More, "More"))
                            .on_click(|_, _, _| {}),
                    )
                },
            },
            Cell {
                state: "Picked",
                draw: |_, _| usual(list_row("r.picked", "Retry failed payments").picked(true)),
            },
            Cell {
                state: "With the keyboard",
                draw: |_, _| usual(list_row("r.ringed", "Name the currency").ringed(true)),
            },
            Cell {
                state: "Unread",
                draw: |_, _| {
                    usual(
                        list_row("r.unread", "Which currency goes first?")
                            .leading(dot(Tone::Waits, "Waits for you"))
                            .trailing(tiny("now").dim())
                            .unread(true),
                    )
                },
            },
            Cell {
                state: "In the menu",
                draw: |_, _| {
                    let mission = |id: &'static str, name| {
                        list_row(id, name)
                            .on(On::Ground)
                            .leading(mark(State::Waiting))
                            .aside("2m")
                            .action(icon_button((id, 1_usize), Icon::More, "More"))
                            .on_click(|_, _, _| {})
                    };
                    usual(
                        column()
                            .gap_0()
                            .child(mission("r.menu1", "Speed up search").picked(true))
                            .child(mission("r.menu2", "Sign in with passkeys")),
                    )
                },
            },
            Cell {
                state: "Files",
                draw: |_, _| {
                    let file = |id: &'static str, name, added, removed| {
                        list_row(id, name)
                            .file()
                            .beside("crates/search/src")
                            .trailing(counts(added, removed).columns())
                            .on_click(|_, _, _| {})
                    };
                    usual(
                        section("r.files", "billing-api")
                            .icon(Icon::Repo)
                            .count(4)
                            .rows([
                                file("r.f1", "index.rs", 128, 41).picked(true),
                                file("r.f2", "query_of_everything.rs", 3, 9),
                                file("r.f3", "watch.rs", 56, 0)
                                    .aside("new")
                                    .aside_tone(Tone::Good),
                                file("r.f4", "poll.rs", 0, 48)
                                    .gone(true)
                                    .aside("deleted")
                                    .aside_tone(Tone::Bad),
                            ]),
                    )
                },
            },
            Cell {
                state: "Long",
                draw: |_, _| {
                    usual(
                        list_row(
                            "r.long",
                            "Move every customer to the new billing before the end of the year",
                        )
                        .under("Waits until the export of last year's invoices has been checked")
                        .leading(Icon::Chat)
                        .trailing(tag("Waits").tone(Tone::Waits)),
                    )
                },
            },
        ],
    },
    Section {
        name: "Section",
        cells: &[
            Cell {
                state: "Open",
                draw: |_, _| {
                    usual(
                        section("sc.open", "Working")
                            .count(3)
                            .action(icon_button("sc.new", Icon::Plus, "New chat"))
                            .on_fold(|_, _, _| {})
                            .rows([
                                list_row("sc.a", "Old invoices")
                                    .leading(works())
                                    .picked(true),
                                list_row("sc.b", "Search is slow").leading(works()),
                                list_row("sc.c", "Dark icons").leading(dot(Tone::Dim, "Quiet")),
                            ]),
                    )
                },
            },
            Cell {
                state: "Folded",
                draw: |_, _| {
                    usual(
                        section("sc.folded", "Finished")
                            .count(12)
                            .folded(true)
                            .on_fold(|_, _, _| {}),
                    )
                },
            },
            Cell {
                state: "Only a heading",
                draw: |_, _| {
                    usual(section("sc.plain", "Today").rows([list_row("sc.d", "Release notes")]))
                },
            },
        ],
    },
    Section {
        name: "Page",
        cells: &[
            Cell {
                state: "With acts",
                draw: |_, cx| {
                    let chat = section("p.chat", "Chat").rows([
                        list_row("p.sound", "Sound when a turn ends")
                            .trailing(toggle("p.sound.on", "").on(true)),
                        list_row("p.view", "Changes").trailing(segmented(
                            "p.view.as",
                            "Changes",
                            ["Split", "Unified"],
                        )),
                    ]);
                    let page = page("p", "Settings")
                        .action(button("p.reset", "Reset").quiet())
                        .action(button("p.file", "Open the file"))
                        .child(body("What you change here is kept on this computer.").wraps())
                        .child(chat);
                    wide(surface(cx).h(TIP).child(page))
                },
            },
            Cell {
                state: "Wide, of rows with columns",
                draw: |_, cx| {
                    let row = list_row("pw.app", "app").aside("2 to pull");
                    let page = page("pw", "Repositories")
                        .wide()
                        .child(section("pw.all", "Folder").rows([row]));
                    wide(surface(cx).h(TIP).child(page))
                },
            },
        ],
    },
    Section {
        name: "Tabs",
        cells: &[
            Cell {
                state: "A few",
                draw: |_, _| {
                    let files = [
                        tab("tb.main", "main.rs"),
                        tab("tb.keys", "keymap.rs").dirty(true),
                        tab("tb.read", "README.md"),
                    ];
                    wide(tabs("tb.few", files).on_close(|_, _, _| {}))
                },
            },
            Cell {
                state: "That stay",
                draw: |_, _| {
                    wide(
                        tabs(
                            "tb.stay",
                            [
                                tab("tb.a", "Mission"),
                                tab("tb.b", "Changes").count(5),
                                tab("tb.c", "Files"),
                                tab("tb.d", "Checks").waits(Some("A check failed")),
                            ],
                        )
                        .picked(0),
                    )
                },
            },
        ],
    },
    Section {
        name: "Long lists",
        cells: &[
            Cell {
                state: "Many tabs",
                draw: |_, _| {
                    let files = (0..12_usize).map(|n| tab(("tb.many", n), format!("part_{n}.rs")));
                    wide(tabs("tb.many", files).picked(5).on_close(|_, _, _| {}))
                },
            },
            Cell {
                state: "Ten thousand files",
                draw: |_, _| {
                    let file = |n, _: &mut App| match n {
                        0 => node("crates").icon(Icon::Folder).open(true),
                        _ => node(format!("file_{n}.rs")).depth(1).icon(Icon::File),
                    };
                    low(tree("tr.many", "Files", 10_000, file).picked(Some(2)))
                },
            },
            Cell {
                state: "A thousand lines",
                draw: |_, _| {
                    let columns = [col("Commit").letters(12), col("Summary")];
                    let row = |n, _: &mut Window, _: &mut App| {
                        vec![
                            code(format!("{:07x}", n * 7_919 + 1_000_003)).into_any_element(),
                            small(format!("Change {n}")).into_any_element(),
                        ]
                    };
                    low(table("tbl.many", "Commits", columns, 1_000, row).on_pick(|_, _, _| {}))
                },
            },
        ],
    },
    Section {
        name: "Work",
        cells: &[
            Cell {
                state: "Done",
                draw: |_, _| {
                    usual(div().px(space::SM).child(work(
                        "wk.done",
                        "Worked for 2m 14s",
                        "12 files, 3 commands",
                    )))
                },
            },
            Cell {
                state: "Open",
                draw: |_, _| {
                    usual(
                        div()
                            .px(space::SM)
                            .child(work("wk.open", "Worked for 14s", "2 files").open(true)),
                    )
                },
            },
            Cell {
                state: "Goes on",
                draw: |_, _| {
                    usual(
                        div()
                            .px(space::SM)
                            .child(work("wk.runs", "Works", "cargo test --all").runs(true)),
                    )
                },
            },
        ],
    },
    Section {
        name: "Steps",
        cells: &[Cell {
            state: "All four",
            draw: |_, _| {
                usual(section("st", "Plan").rows([
                    step("st.a", "Read how invoices are kept", Step::Done),
                    step("st.b", "Keep them for a year", Step::Runs).under("Writes the migration"),
                    step("st.c", "Ask the reviewers", Step::Stuck).under("GitLab does not answer"),
                    step("st.d", "Merge", Step::Waits),
                ]))
            },
        }],
    },
    Section {
        name: "Tree",
        cells: &[
            Cell {
                state: "Files",
                draw: |_, _| {
                    let files = |n, _: &mut App| match n {
                        0 => node("crates").icon(Icon::Folder).open(true),
                        1 => node("kit").depth(1).icon(Icon::Folder).open(true),
                        2 => {
                            (node("lib.rs").depth(2).icon(Icon::File)).aside("Changed", Tone::Waits)
                        }
                        3 => node("tokens.rs").depth(2).icon(Icon::File),
                        4 => node("ui-of-the-whole-window")
                            .depth(1)
                            .icon(Icon::Folder)
                            .open(false)
                            .aside("feature/customer-notification-preferences", Tone::Dim),
                        _ => node("Cargo.toml").icon(Icon::File),
                    };
                    usual(tree("tr.files", "Files", 6, files).picked(Some(3)))
                },
            },
            Cell {
                state: "Settings",
                draw: |_, _| {
                    let pages = |n, _: &mut App| match n {
                        0 => node("Look").open(true),
                        1 => node("Theme").depth(1),
                        2 => node("Text").depth(1),
                        3 => node("Agents").open(false),
                        _ => node("Accounts").open(false),
                    };
                    usual(tree("tr.set", "Settings", 5, pages).picked(Some(1)))
                },
            },
        ],
    },
    Section {
        name: "Table",
        cells: &[Cell {
            state: "Sorted",
            draw: |_, _| {
                let columns = [
                    col("Model"),
                    col("Tokens").letters(12).right(),
                    col("Cost").letters(10).right(),
                ];
                let row = |n: usize, _: &mut Window, _: &mut App| {
                    let (model, tokens, cost) = MODELS[n];
                    [model, tokens, cost]
                        .map(|t| small(t).into_any_element())
                        .into()
                };
                wide(
                    table("tbl.sorted", "Usage", columns, MODELS.len(), row)
                        .sorted(1, Sort::Down)
                        .on_sort(|_, _, _| {})
                        .picked(Some(1))
                        .on_pick(|_, _, _| {}),
                )
            },
        }],
    },
    Section {
        name: "Banner",
        cells: &[
            Cell {
                state: "Good to know",
                draw: |_, _| {
                    wide(
                        banner("bn.update", "0.11.0 is ready to install")
                            .button(button("bn.restart", "Restart")),
                    )
                },
            },
            Cell {
                state: "Waits",
                draw: |_, _| {
                    wide(
                        banner("bn.push", "Two commits are only on this computer")
                            .tone(Tone::Waits)
                            .button(button("bn.push.now", "Push")),
                    )
                },
            },
            Cell {
                state: "Bad and long",
                draw: |_, _| {
                    wide(
                        banner(
                            "bn.bad",
                            "GitLab has not answered since 14:20, so the checks may be older than they look",
                        )
                        .tone(Tone::Bad)
                        .button(button("bn.again", "Try again")),
                    )
                },
            },
        ],
    },
    Section {
        name: "Empty",
        cells: &[
            Cell {
                state: "With a button",
                draw: |_, _| {
                    usual(
                        empty("No repositories yet")
                            .button(button("e.add", "Add a folder").icon(Icon::Plus)),
                    )
                },
            },
            Cell {
                state: "Only words",
                draw: |_, _| usual(empty("Nothing waits for you")),
            },
        ],
    },
    Section {
        name: "Settings",
        cells: &[Cell {
            state: "A group",
            draw: |_, _| {
                usual(
                    settings()
                        .title("Text")
                        .child(
                            setting("st.mode", "Mode")
                                .about("System follows the computer")
                                .control(
                                    segmented("st.modes", "Mode", ["System", "Light", "Dark"])
                                        .picked(0),
                                ),
                        )
                        .child(
                            setting("st.fetch", "Fetch in the background")
                                .about("The remote refused the last one")
                                .tone(Tone::Bad)
                                .control(toggle("st.on", "Fetch in the background").on(true)),
                        ),
                )
            },
        }],
    },
    Section {
        name: "Meter",
        cells: &[
            Cell {
                state: "Usual",
                draw: |_, _| meter("mt.usual", "31% of a week", 0.31).into_any_element(),
            },
            Cell {
                state: "Nearly out",
                draw: |_, _| {
                    meter("mt.near", "88% of a week", 0.88)
                        .tone(Tone::Waits)
                        .into_any_element()
                },
            },
            Cell {
                state: "Out",
                draw: |_, _| {
                    meter("mt.out", "The week is used up", 1.)
                        .tone(Tone::Bad)
                        .into_any_element()
                },
            },
            Cell {
                state: "At the end of a narrow row",
                draw: |_, _| {
                    let bar = meter("mt.narrow", "31% of a week", 0.31);
                    let row = list_row("mt.row", "Old invoices").trailing(bar);
                    div().w(window::rail()).child(row).into_any_element()
                },
            },
        ],
    },
    Section {
        name: "Notice",
        cells: &[Cell {
            state: "What was done, a failure, and more of them",
            draw: |_, cx| {
                let done = notice(
                    "nt.done",
                    Tone::Good,
                    "Fetched 6 repositories",
                    "4s",
                    |_, _| {},
                );
                let failed = notice(
                    "nt.bad",
                    Tone::Bad,
                    "CI failed in billing-api",
                    "",
                    |_, _| {},
                )
                .act(Some(button("nt.look", "Look at it")))
                .child(small("2 tests failed").dim());
                let more = more_notices(4, |_, _| {}, cx);
                let cards = [
                    more.into_any_element(),
                    done.into_any_element(),
                    failed.into_any_element(),
                ];
                let cards = column().w(size::notice()).children(cards);
                within(theme(cx).colors.panel(), cards).into_any_element()
            },
        }],
    },
    Section {
        name: "Palette",
        cells: &[
            Cell {
                state: "Found",
                draw: |window, cx| {
                    let state = find("pl.found", "inv", window, cx);
                    let rows = |n: usize, _: &mut Window, _: &mut App| match n {
                        0 => found_group("pl.do", "Actions").into_any_element(),
                        1 => found("pl.new", "New invoice", &[4, 5, 6])
                            .lead(Icon::Plus)
                            .keys("⌘N")
                            .lit(true)
                            .into_any_element(),
                        2 => found("pl.void", "Void an invoice", &[8, 9, 10])
                            .off(Some("Open an invoice first"))
                            .into_any_element(),
                        3 => found_group("pl.open", "Files").into_any_element(),
                        _ => found("pl.b", "invoice.rs", &[0, 1, 2])
                            .lead(Icon::File)
                            .place("crates/billing/src", &[])
                            .aside("billing-api")
                            .into_any_element(),
                    };
                    let typed = field("pl.found.field", &state, "Find");
                    let face = palette("pl.found.face", "Find", typed, |_, _| {})
                        .rows("pl.rows", 5, &UniformListScrollHandle::new(), rows)
                        .hint(Some("Enter to open"))
                        .face(cx);
                    within(theme(cx).colors.panel(), face).into_any_element()
                },
            },
            Cell {
                state: "With a long note, under the actions of a row too",
                draw: |_, cx| {
                    let of = |id: &'static str| {
                        found(id, "customer-notifications", &[])
                            .aside("feature/customer-notification-preferences")
                    };
                    let go = row_more("pl.go", "More", |_, _, _| {}, cx);
                    usual(
                        column()
                            .gap_0()
                            .child(of("pl.note"))
                            .child(of("pl.over").hover_end(true, go)),
                    )
                },
            },
            Cell {
                state: "Nothing found",
                draw: |window, cx| {
                    let state = find("pl.none", "zebra", window, cx);
                    let typed = field("pl.none.field", &state, "Find");
                    let face = palette("pl.none.face", "Find", typed, |_, _| {})
                        .none("pl.none.words", "Nothing found")
                        .face(cx);
                    within(theme(cx).colors.panel(), face).into_any_element()
                },
            },
        ],
    },
];
