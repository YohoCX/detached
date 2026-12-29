//! Notes on the lines of a diff, which wait in the mission until they go to its agent together.

use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Entity, Global, InteractiveElement, IntoElement, ParentElement, SharedString, Styled,
    Window, div,
};
use kernel::diff_notes::Review;
pub(super) use kernel::diff_notes::{Anchor, Note};
use kernel::doc::DiffDoc;
use kernel::workspace::Workspace;
use kit::basis::{column, row, small};
use kit::controls::{Item, button, item, menu, split_button};
use kit::diff::{Line, Side};
use kit::theme::colors;
use kit::tokens::{height, space};

use super::super::tell::{tell, tell_repo};
use super::Changes;
use crate::window::confirm;
use detached_core::git::patch::FilePatch;
use detached_core::types::DiffSide;

pub(super) fn review(cx: &App) -> Option<Review> {
    let w = Workspace::get(cx);
    w.id()?;
    Some(Review::new(w.scope_id(), w.session_id()))
}

fn all(only: Option<&str>, cx: &App) -> Vec<Note> {
    let mut notes = review(cx).map_or_else(Vec::new, |review| review.notes(cx));
    if let Some(repo) = only {
        let w = Workspace::get(cx);
        let key = w.path_key(repo);
        notes.retain(|note| w.path_key(&note.anchor.doc.repo) == key);
    }
    notes
}

/// The notes on the lines of `doc` that still read as they did, also those written in another
/// comparison of the same new side.
pub(super) fn of(doc: &DiffDoc, patch: &FilePatch, cx: &App) -> Vec<(Line, Note)> {
    let mine = all(None, cx).into_iter().filter(|Note { anchor, .. }| {
        let of = &anchor.doc;
        let same_new = anchor.side == DiffSide::New
            && (&of.repo, &of.path, &of.right) == (&doc.repo, &doc.path, &doc.right);
        (of == doc || same_new)
            && patch.line(anchor.side.clone(), anchor.line) == Some(&*anchor.source)
    });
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
pub(super) fn save(review: &Review, anchor: &Anchor, words: &str, cx: &mut App) {
    match words.trim().is_empty() {
        true => review.resolve(anchor, cx),
        false => review.save(anchor.clone(), words, cx),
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
    // A row of two sides may have two notes with one number.
    let at = note.anchor.line as usize * 2 + usize::from(note.anchor.side == DiffSide::Old);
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
            button(("note.edit", at), "Edit")
                .quiet()
                .on_click(move |_, w, cx| edit(w, cx)),
        )
        .child(
            button(("note.drop", at), "Remove")
                .quiet()
                .on_click(move |_, w, cx| drop_it(w, cx)),
        )
}

/// The notes are on their way to the agent.
struct Sending;

impl Global for Sending {}

/// Gives every note to the agent as one message; they are gone from here once it has it.
fn send(only: Option<String>, cx: &mut App) {
    let Some(review) = review(cx) else {
        return;
    };
    let notes = all(only.as_deref(), cx);
    let Some(words) = Review::prompt_for(&notes) else {
        return;
    };
    cx.set_global(Sending);
    let told = match only {
        Some(repo) => tell_repo(repo, words, cx),
        None => tell(words, cx),
    };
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

fn go(i: usize, note: &Note, view: Entity<Changes>) -> Item {
    let doc = note.anchor.doc.clone();
    let name = note.anchor.doc.path.rsplit('/').next().unwrap_or_default();
    let words = crate::util::first_line(&note.body);
    item(("note", i), format!("{name}:{} {words}", note.anchor.line)).on_click(move |_, cx| {
        view.update(cx, |this, cx| this.open_doc(doc.clone(), cx));
    })
}

/// `Send 3 notes`, with the notes behind its arrow; nothing without notes.
pub(super) fn foot(
    view: Entity<Changes>,
    only: Option<&str>,
    cx: &App,
) -> Option<impl IntoElement + use<>> {
    let notes = all(only, cx);
    let words = match notes.len() {
        0 => return None,
        n => format!("Send {}", kit::fmt::count(n, "note", "notes")),
    };
    let only = only.map(str::to_owned);
    let send_only = only.clone();
    let send = button("changes.send", SharedString::from(words))
        .main()
        .grey((cx.has_global::<Sending>()).then_some("They are on their way"))
        .on_click(move |_, _, cx| send(send_only.clone(), cx));
    let more = split_button(send, "The notes", move |_| {
        let list = notes.iter().enumerate();
        let list = list.fold(menu(), |menu, (i, note)| {
            menu.item(go(i, note, view.clone()))
        });
        let clear_only = only.clone();
        list.line().item(
            item("clear", "Remove them all…")
                .danger()
                .on_click(move |window, cx| {
                    let says = "What is written in them is gone for good.";
                    let clear_only = clear_only.clone();
                    let go = move |_: &mut Window, cx: &mut App| {
                        if let Some(review) = review(cx) {
                            match clear_only.as_deref() {
                                Some(repo) => review.sent(&all(Some(repo), cx), cx),
                                None => review.clear(cx),
                            }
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
