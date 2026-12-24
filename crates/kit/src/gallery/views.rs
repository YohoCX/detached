use gpui_kit::{
    AnyElement, App, IntoElement, ParentElement, Styled, UniformListScrollHandle, Window, div,
};

use super::{Cell, Section};
use crate::basis::{column, raised, small};
use crate::code::{Code, EditorState, Mark, Notes, ProblemNote, Word, card, code, lines, log};
use crate::diff::{File, Line, Mode, Side, State, diff};
use crate::highlight::Language;
use crate::tokens::{height, sheet, space};

const TEXT: &str = "\
/// Sends an invoice again, at most `LIMIT` times.
pub fn retry(invoice: &Invoice, client: &Client) -> Result<Receipt> {
    let mut left = LIMIT;
    loop {
        match client.send(invoice) {
            Ok(receipt) => return Ok(receipt),
            Err(e) if left == 0 => return Err(e),
            Err(e) => {
                log::warn!(\"invoice {}: {e}, {left} left\", invoice.id);
                left -= 1; // The client waits by itself.
            }
        }
    }
}
";

const LOG: [&str; 3] = [
    "$ cargo test",
    "   Compiling billing v0.3.1",
    "test result: ok. 41 passed",
];

const CARD: &str = "\
pub fn query(&self, text: &str) -> Vec<Hit> {
    self.index.read().search(text)
}
";

const PATCH: &str = "\
@@ -1,7 +1,8 @@
 use crate::client::Client;
 
-const LIMIT: usize = 3;
+const LIMIT: usize = 5;
 
 pub fn retry(invoice: &Invoice) -> Result<Receipt> {
-    client.send(invoice)
+    let client = Client::new(\"billing\");
+    client.send_again(invoice, LIMIT)
 }
@@ -40,3 +41,2 @@
 impl Receipt {
-    // Nobody asks for it.
     pub id: u64,
";

const LONG: &str = "\
@@ -1,2 +1,2 @@
 fn total(invoices: &[Invoice]) -> Money {
-    invoices.iter().filter(|invoice| invoice.is_paid()).map(|invoice| invoice.total()).fold(Money::ZERO, |sum, next| sum + next)
+    invoices.iter().filter(|invoice| invoice.is_paid() && !invoice.is_refunded()).map(|invoice| invoice.total()).sum::<Money>()
";

fn place(view: impl IntoElement) -> AnyElement {
    div()
        .w(sheet::WIDE)
        .max_w_full()
        .h(height::line() * 16.)
        .child(view)
        .into_any_element()
}

fn text(
    id: &'static str,
    text: &'static str,
    window: &mut Window,
    cx: &mut App,
    dress: impl FnOnce(Code) -> Code,
) -> AnyElement {
    let state = window.use_keyed_state(id, cx, |window, cx| {
        EditorState::new(window, cx)
            .language("rust")
            .default_value(text)
    });
    place(dress(code("retry.rs", &state)))
}

fn change(
    id: &'static str,
    patch: &'static str,
    mode: Mode,
    window: &mut Window,
    cx: &mut App,
    note: Option<Line>,
) -> AnyElement {
    let state = window.use_keyed_state(id, cx, |_, cx| {
        let rust = Language::of_path("retry.rs");
        let file = File::parse(patch, rust).unwrap_or_else(|_| File::unchanged(patch, rust));
        let mut state = State::new(mode, cx);
        state.set_file(file, cx);
        state
    });
    let view = diff("retry.rs", &state);
    place(match note {
        Some(line) => view.note(line, |_, _| {
            column()
                .p(space::MD)
                .child(small("Five times is a lot when the bank is down.").wraps())
        }),
        None => view,
    })
}

pub(super) const SECTIONS: &[Section] = &[
    Section {
        name: "Code",
        cells: &[
            Cell {
                state: "To read",
                draw: |w, cx| text("code.read", TEXT, w, cx, |code| code),
            },
            Cell {
                state: "To edit",
                draw: |w, cx| text("code.edit", TEXT, w, cx, |code| code.editable(true)),
            },
            Cell {
                state: "Words found",
                draw: |w, cx| text("code.found", TEXT, w, cx, |code| code.finding("invoice")),
            },
            Cell {
                state: "Read by a plugin",
                draw: |w, cx| {
                    let notes = Notes {
                        marks: vec![Mark {
                            line: 2,
                            title: "Run retry".into(),
                        }],
                        colors: Vec::new(),
                        problems: vec![ProblemNote {
                            line: 9,
                            chars: None,
                            error: false,
                            message: "The log is long".into(),
                        }],
                    };
                    text("code.notes", TEXT, w, cx, |code| {
                        code.notes(Some(notes.into()))
                    })
                },
            },
            Cell {
                state: "Words to insert",
                draw: |w, cx| {
                    let state = w.use_keyed_state("code.words.gallery", cx, |window, cx| {
                        let mut state = EditorState::new(window, cx)
                            .language("text")
                            .default_value("GET {{H\n");
                        let end = "GET {{H".len();
                        state.set_selected_range(end..end, cx);
                        state
                    });
                    let words = vec![
                        Word {
                            label: "HOST".into(),
                            insert: "HOST}}".into(),
                            about: Some("environment".into()),
                        },
                        Word {
                            label: "TOKEN".into(),
                            insert: "TOKEN}}".into(),
                            about: Some("secret".into()),
                        },
                        Word {
                            label: "$uuid".into(),
                            insert: "$uuid}}".into(),
                            about: Some("random UUID".into()),
                        },
                        Word {
                            label: "$timestamp".into(),
                            insert: "$timestamp}}".into(),
                            about: Some("Unix time".into()),
                        },
                    ];
                    place(code("api.http", &state).editable(true).showing_words(words))
                },
            },
            Cell {
                state: "Empty",
                draw: |w, cx| text("code.empty", "", w, cx, |code| code.editable(true)),
            },
        ],
    },
    Section {
        name: "Code in a text",
        cells: &[
            Cell {
                state: "Changed",
                draw: |_, _| {
                    let text = lines("card.lines", Language::of_path("a.rs"), CARD);
                    let card = card("card", "retry.rs").counts(3, 9).copy(CARD);
                    (div().w(sheet::USUAL))
                        .child(card.child(text))
                        .into_any_element()
                },
            },
            Cell {
                state: "On a card",
                draw: |_, cx| {
                    let text = lines("inset.lines", Language::of_path("a.rs"), CARD);
                    let code = card("inset", "retry.rs").inset().copy(CARD);
                    (raised(cx).w(sheet::USUAL))
                        .child(code.child(text))
                        .into_any_element()
                },
            },
        ],
    },
    Section {
        name: "A program's log",
        cells: &[Cell {
            state: "Usual",
            draw: |_, cx| {
                let line = |n: usize, _: &mut Window, _: &mut App| div().child(LOG[n]);
                let scroll = UniformListScrollHandle::new();
                column()
                    .w(sheet::USUAL)
                    .h(height::line() * 5.)
                    .child(log("log", (LOG.len(), 1), &scroll, line, cx))
                    .into_any_element()
            },
        }],
    },
    Section {
        name: "Diff",
        cells: &[
            Cell {
                state: "Split",
                draw: |w, cx| change("diff.split", PATCH, Mode::Split, w, cx, None),
            },
            Cell {
                state: "Unified",
                draw: |w, cx| change("diff.unified", PATCH, Mode::Unified, w, cx, None),
            },
            Cell {
                state: "With a note",
                draw: |w, cx| {
                    let line = Line::new(Side::New, 3);
                    change("diff.note", PATCH, Mode::Split, w, cx, Some(line))
                },
            },
            Cell {
                state: "Long lines, split",
                draw: |w, cx| change("diff.wraps", LONG, Mode::Split, w, cx, None),
            },
            Cell {
                state: "Long lines, unified",
                draw: |w, cx| change("diff.long", LONG, Mode::Unified, w, cx, None),
            },
        ],
    },
];
