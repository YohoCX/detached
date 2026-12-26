use gpui_kit::base::input::{InlineToken, InputContent};
use gpui_kit::{AnyElement, App, IntoElement, ParentElement, Styled, Window, div};

use super::{Cell, Section};
use crate::Tone;
use crate::basis::{Icon, column, row, small};
use crate::controls::{AreaState, button, icon_button, item, menu};
use crate::patterns::{Composer, agent, composer, gauge, list_row, pick};
use crate::tokens::{ICON, ICON_SMALL, space, width};

fn sign(id: &str) -> AnyElement {
    match id {
        "tests" => Icon::Agent.size(ICON_SMALL).into_any_element(),
        "home" => Icon::Machine.size(ICON_SMALL).into_any_element(),
        _ => Icon::Repo.size(ICON_SMALL).into_any_element(),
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
    w: &mut Window,
    cx: &mut App,
    dress: impl FnOnce(Composer) -> Composer,
) -> AnyElement {
    let state = w.use_keyed_state(id, cx, |w, cx| {
        let mut state = AreaState::new(w, cx)
            .auto_grow(1, 10)
            .placeholder("Write, or / for commands");
        state.set_value(content(text), w, cx);
        state
    });
    let field = composer(id, &state, sign)
        .lead(icon_button((id, 1usize), Icon::Plus, "Add files"))
        .lead(agent((id, 2usize), "Opus 5.6", ""))
        .lead(pick((id, 3usize), "High").firm())
        .lead(pick((id, 4usize), "On its own"));
    column()
        .w(width::input())
        .max_w_full()
        .child(dress(field))
        .into_any_element()
}

/// Messages that wait until the agent is free.
pub(super) fn queue() -> impl IntoElement {
    let waits = |n: usize, text| {
        let does = row()
            .gap_0()
            .child(button(("now", n), "Send now").quiet())
            .child(icon_button(("drop", n), Icon::Close, "Remove"));
        list_row(("queued", n), text)
            .leading(div().w(ICON).child(small(n.to_string()).faint()))
            .trailing(does)
    };
    column()
        .gap_0()
        .child(waits(1, "Then write the release notes for both repos"))
        .child(waits(2, "And check that the old index is deleted on start"))
}

fn full(n: usize, part: u64, tone: Tone) -> impl IntoElement {
    gauge(("m.full", n), Some(part), tone)
        .says(format!("Context {part}%"))
        .tip(format!("{part}% of the context is full"))
        .menu(|_| menu().item(item("m.full.files", "Files").place("48.0k")))
}

/// Where new work goes.
fn place() -> impl IntoElement {
    row()
        .gap(space::XS)
        .child(
            button("p.repos", "web-client, billing-api")
                .quiet()
                .icon(Icon::Repo),
        )
        .child(button("p.branch", "from main").quiet().icon(Icon::Branch))
        .child(button("p.machine", "MacBook").quiet().icon(Icon::Machine))
        .child(div().flex_1())
        .child(button("p.issue", "From an issue").quiet())
}

const ASKED: &str = "Ask [tests|Tests worker] to repeat the run in [web|web-client], this time on [home|home server].";

pub const SECTIONS: &[Section] = &[Section {
    name: "Message",
    cells: &[
        Cell {
            state: "Written",
            draw: |w, cx| write("m.written", ASKED, w, cx, |m| m),
        },
        Cell {
            state: "Empty, the context is nearly full",
            draw: |w, cx| write("m.empty", "", w, cx, |m| m.trail(full(1, 91, Tone::Bad))),
        },
        Cell {
            state: "How full the context is",
            draw: |_, _| {
                row()
                    .child(gauge("m.unknown", None, Tone::Dim).says("Context"))
                    .child(full(2, 34, Tone::Dim))
                    .child(full(3, 74, Tone::Waits))
                    .child(full(4, 91, Tone::Bad))
                    .into_any_element()
            },
        },
        Cell {
            state: "The agent works",
            draw: |w, cx| write("m.works", "", w, cx, |m| m.works(true)),
        },
        Cell {
            state: "The agent stops",
            draw: |w, cx| write("m.stops", "", w, cx, |m| m.works(true).stopping(true)),
        },
        Cell {
            state: "The agent works, messages wait",
            draw: |w, cx| {
                write(
                    "m.queue",
                    "Use the new index in the tests too",
                    w,
                    cx,
                    |m| m.works(true).over(queue()),
                )
            },
        },
        Cell {
            state: "New work",
            draw: |w, cx| write("m.new", "", w, cx, |m| m.over(place())),
        },
    ],
}];
