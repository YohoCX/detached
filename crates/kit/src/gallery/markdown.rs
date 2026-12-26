use gpui_kit::{AnyElement, App, AppContext, IntoElement, ParentElement, Pixels, Styled, Window};

use super::{Cell, Section};
use crate::basis::column;
use crate::markdown::{Markdown, Options};
use crate::tokens::sheet;

const ANSWER: &str = r#"## Old invoices

They stay for **a year** now, as the *auditors* ask. The limit is `KEEP_DAYS` in [the settings](src/settings.rs):

```rust
/// Days an invoice is kept.
const KEEP_DAYS: u32 = 365;

fn is_old(invoice: &Invoice, today: Date) -> bool {
    today - invoice.date > KEEP_DAYS // and not a day less
}
```

1. The migration runs at night.
2. Nothing is deleted before the first of March.
   - [x] a copy is made
   - [ ] the auditors have seen it

> Deleted invoices do not come back.

| Year | Invoices | Size |
| --- | ---: | ---: |
| 2025 | 18,204 | 1.2 GB |
| 2026 | 21,950 | 1.6 GB |
"#;

const WIDE: &str = "\
| Service | Who looks at it | Before | After | What the bank answered |
| --- | --- | ---: | ---: | --- |
| `customer_notification_preferences` | Payments | 812 ms | 46 ms | It takes the card again |
| `international_settlement` | Platform | 640 ms | 51 ms | It asks to try again in an hour |
";

const DIAGRAM: &str = "```mermaid\ngraph LR\n  Order --> Invoice --> Archive\n```";
const BROKEN: &str = "```mermaid\ngraph LR; Order -->\n```";

fn text(
    id: &'static str,
    source: &'static str,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let text = window.use_keyed_state(id, cx, |_, cx| {
        cx.new(|cx| Markdown::new(source, Options::default(), cx))
    });
    let text = text.read(cx).clone();
    column()
        .w(width)
        .max_w_full()
        .child(text)
        .into_any_element()
}

pub(super) const SECTIONS: &[Section] = &[Section {
    name: "Markdown",
    cells: &[
        Cell {
            state: "An answer",
            draw: |w, cx| text("m.answer", ANSWER, sheet::WIDE, w, cx),
        },
        Cell {
            state: "A table wider than its place",
            draw: |w, cx| text("m.wide", WIDE, sheet::USUAL, w, cx),
        },
        Cell {
            state: "A diagram",
            draw: |w, cx| text("m.diagram", DIAGRAM, sheet::USUAL, w, cx),
        },
        Cell {
            state: "One that cannot be drawn",
            draw: |w, cx| text("m.broken", BROKEN, sheet::USUAL, w, cx),
        },
    ],
}];
