//! Notes on the lines of a diff, which wait in the mission until they go to its agent together.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Global, InteractiveElement, IntoElement, ParentElement, SharedString, Styled, Window, div,
};
pub(super) use kernel::diff_notes::Anchor;
use kernel::diff_notes::{Note, Review};
use kernel::doc::DiffDoc;
use kernel::workspace::Workspace;
use kit::basis::{column, row, small};
use kit::controls::{Item, button, item, menu, split_button};
use kit::diff::{Line, Side};
use kit::theme::colors;
use kit::tokens::{height, space};

use super::super::tell::tell;
use crate::window::confirm;
use detached_core::types::DiffSide;

fn review(cx: &App) -> Option<Review> {
    let w = Workspace::get(cx);
    Some(Review::new(w.id()?, w.session_id()))
}

fn all(cx: &App) -> Vec<Note> {
    review(cx).map_or_else(Vec::new, |review| review.notes(cx))
}

pub(super) fn on(anchor: &Anchor, cx: &App) -> Option<Note> {
    all(cx).into_iter().find(|note| note.anchor == *anchor)
}

/// The notes on the lines of `doc`.
pub(super) fn of(doc: &DiffDoc, cx: &App) -> Vec<(Line, Note)> {
    let mine = all(cx).into_iter().filter(|note| note.anchor.doc == *doc);
    mine.map(|note| {
        let side = match note.anchor.side {
            DiffSide::Old => Side::Old,
            DiffSide::New => Side::New,
        };
        (Line::new(side, note.anchor.line as usize), note)
    })
    .collect()
}

/// Keeps `words` on their line; without words the note goes.
pub(super) fn save(anchor: Anchor, words: &str, cx: &mut App) {
    match review(cx) {
        Some(review) if words.trim().is_empty() => review.resolve(&anchor, cx),
        Some(review) => review.save(anchor, words, cx),
        None => {}
    }
}

pub(super) fn drop_note(anchor: &Anchor, cx: &mut App) {
    if let Some(review) = review(cx) {
        review.resolve(anchor, cx);
        cx.refresh_windows();
    }
}

/// A note under its line.
pub(super) fn written<E, D>(note: &Note, edit: E, drop_it: D) -> impl IntoElement + use<E, D>
where
    E: Fn(&mut Window, &mut App) + 'static,
    D: Fn(&mut Window, &mut App) + 'static,
{
    let line = note.anchor.line as usize;
    let (edit_id, drop_id) = match note.anchor.side {
        DiffSide::Old => ("note.edit.old", "note.drop.old"),
        DiffSide::New => ("note.edit.new", "note.drop.new"),
    };
    row()
        .p(space::SM)
        .items_start()
        .child(
            div()
                .flex_1()
                .min_w_0()
                // Its first line stands level with the buttons' words.
                .pt((height::control() - height::words()) / 2.)
                .child(small(note.body.clone()).wraps()),
        )
        .child(
            button((edit_id, line), "Edit")
                .quiet()
                .on_click(move |_, w, cx| edit(w, cx)),
        )
        .child(
            button((drop_id, line), "Remove")
                .quiet()
                .on_click(move |_, w, cx| drop_it(w, cx)),
        )
}

/// The notes are on their way to the agent.
struct Sending;

impl Global for Sending {}

/// Gives every note to the agent as one message; they are gone from here once it has it.
fn send(cx: &mut App) {
    let Some(review) = review(cx) else {
        return;
    };
    let notes = review.notes(cx);
    let Some(words) = review.prompt(cx) else {
        return;
    };
    cx.set_global(Sending);
    let told = tell(words, cx);
    kernel::spawn(cx, async move |cx| {
        let told = told.await;
        cx.update(|cx| {
            cx.remove_global::<Sending>();
            if told {
                review.sent(&notes, cx);
            }
            cx.refresh_windows();
        });
    })
    .detach();
}

fn go(i: usize, note: &Note) -> Item {
    let doc = note.anchor.doc.clone();
    let name = note.anchor.doc.path.rsplit('/').next().unwrap_or_default();
    let words = crate::util::first_line(&note.body);
    item(("note", i), format!("{name}:{} {words}", note.anchor.line))
        .on_click(move |window, cx| super::show(doc.clone(), window, cx))
}

/// `Send 3 notes`, with the notes behind its arrow; nothing without notes.
pub(super) fn foot(cx: &App) -> Option<impl IntoElement + use<>> {
    let notes = all(cx);
    let words = match notes.len() {
        0 => return None,
        n => format!("Send {}", kit::fmt::count(n, "note", "notes")),
    };
    let send = button("changes.send", SharedString::from(words))
        .main()
        .grey((cx.has_global::<Sending>()).then_some("They are on their way"))
        .on_click(|_, _, cx| send(cx));
    let more = split_button(send, "The notes", move |_| {
        let list = notes.iter().enumerate();
        let list = list.fold(menu(), |menu, (i, note)| menu.item(go(i, note)));
        list.line().item(
            item("clear", "Remove them all…")
                .danger()
                .on_click(|window, cx| {
                    let says = "What is written in them is gone for good.";
                    let go = |_: &mut Window, cx: &mut App| {
                        if let Some(review) = review(cx) {
                            review.clear(cx);
                            cx.refresh_windows();
                        }
                    };
                    confirm("notes.sure", "Remove all notes?", says, ("Remove", go))
                        .show(window, cx);
                }),
        )
    });
    Some(
        column()
            .id("changes.notes")
            .test_support()
            .flex_none()
            .py(space::SM)
            .border_t_1()
            .border_color(colors(cx).line)
            .child(row().justify_end().child(more)),
    )
}
