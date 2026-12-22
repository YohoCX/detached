use gpui_kit::base::input::{InlineToken, InputContent};
use gpui_kit::{AnyElement, App, Hsla, IntoElement, ParentElement, Styled, Window, rgb};

use super::{Cell, Section};
use crate::basis::{Icon, column};
use crate::controls::{AreaState, round_button};
use crate::patterns::{composer, engine};
use crate::tokens::width;

const CORAL: u32 = 0xe07a5f;
const GREEN: u32 = 0x4cc38a;

fn drawn(id: &str) -> (Icon, Option<Hsla>) {
    match id {
        "astra" => (Icon::Conductor, Some(rgb(GREEN).into())),
        "home" => (Icon::Machine, None),
        _ => (Icon::Repo, None),
    }
}

/// `text` with a mark for every `[id|label]` in it.
fn content(text: &str) -> InputContent {
    let (mut plain, mut marks) = (String::new(), Vec::new());
    for (n, part) in text.split(['[', ']']).enumerate() {
        let Some((id, label)) = part.split_once('|').filter(|_| n % 2 == 1) else {
            plain.push_str(part);
            continue;
        };
        let from = plain.len();
        plain.push_str(label);
        let token = InlineToken::new(id.to_string(), label.to_string());
        marks.push((from..plain.len(), token));
    }
    let mut content = InputContent::new(plain);
    for (range, token) in marks {
        content = content
            .with_token(range, token)
            .expect("the label is in the text");
    }
    content
}

pub(super) fn write(
    id: &'static str,
    text: &'static str,
    works: bool,
    w: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let state = w.use_keyed_state(id, cx, |w, cx| {
        let mut state = AreaState::new(w, cx)
            .auto_grow(1, 10)
            .placeholder("Say what to do. @ for agents, machines and repos, / for commands");
        state.set_value(content(text), w, cx);
        state
    });
    let model = engine(
        (id, 1usize),
        Icon::Spark,
        rgb(CORAL).into(),
        "Opus 5.6",
        "High",
    );
    column()
        .w(width::chat())
        .max_w_full()
        .child(
            composer(id, &state, drawn)
                .works(works)
                .lead(round_button((id, 2usize), Icon::Plus, "Add files"))
                .trail(model),
        )
        .into_any_element()
}

pub const SECTIONS: &[Section] = &[Section {
    name: "Message",
    cells: &[
        Cell {
            state: "Written",
            draw: |w, cx| {
                let text = "The plan is good. Have [astra|Astra] review it, then measure [web|web-client] on the [home|home server].";
                write("m.written", text, false, w, cx)
            },
        },
        Cell {
            state: "Empty",
            draw: |w, cx| write("m.empty", "", false, w, cx),
        },
        Cell {
            state: "The agent works",
            draw: |w, cx| write("m.works", "", true, w, cx),
        },
    ],
}];
