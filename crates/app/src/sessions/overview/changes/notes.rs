use std::rc::Rc;

use detached_core::types::DiffSide as PatchSide;
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Render,
    StatefulInteractiveElement, Styled, WeakEntity, Window, div, prelude::FluentBuilder,
};
use kernel::activity::Activity;
use kernel::diff_notes::{Anchor, Note};
use kernel::workspace::Workspace;

use super::WorkingChanges;
use crate::files::{Annotation, DiffOptions, DiffSide, OnAdd};
use crate::ui::theme::{mono, room};
use crate::ui::{self, Signal, space, text, theme};
use crate::{chat, util};
use crate::ui::key_hints::HintClick;

pub(super) struct Draft {
    anchor: Anchor,
    input: Entity<TextareaState>,
}

enum Destination {
    Session,
    Existing(String, u32),
    New,
}

impl WorkingChanges {
    pub(super) fn review_options(&self, cx: &Context<Self>) -> DiffOptions {
        let on_add = self.review.as_ref().map(|_| {
            let changes = cx.weak_entity();
            Rc::new(move |side, line, _, w: &mut Window, cx: &mut App| {
                let changes = changes.clone();
                // A gutter press can arrive while the diff itself is being updated.
                w.defer(cx, move |w, cx| {
                    changes
                        .update(cx, |this, cx| this.add_note(side, line, w, cx))
                        .ok();
                });
            }) as OnAdd
        });
        DiffOptions {
            on_add,
            ..Default::default()
        }
    }

    fn add_note(&mut self, side: DiffSide, line: u32, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(doc), Some(diff)) = (&self.selected, &self.inline_diff) else {
            return;
        };
        let Some(source) = diff.read(cx).note_line(side, line) else {
            return;
        };
        let anchor = Anchor {
            doc: doc.clone(),
            side: match side {
                DiffSide::Original => PatchSide::Old,
                DiffSide::Modified => PatchSide::New,
            },
            line,
            source: source.into(),
        };
        self.edit_note(anchor, w, cx);
    }

    fn edit_note(&mut self, anchor: Anchor, w: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &self.draft {
            draft.input.update(cx, |input, cx| input.focus(w, cx));
            return;
        }
        let Some(review) = &self.review else { return };
        let body = review
            .notes(cx)
            .into_iter()
            .find(|note| note.anchor == anchor)
            .map_or_else(String::new, |note| note.body);
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(2, 4)
                .placeholder("Write a diff note…")
                .default_value(body)
        });
        input.update(cx, |input, cx| input.focus(w, cx));
        self.draft = Some(Draft { anchor, input });
        cx.notify();
    }

    fn save_note(&mut self, cx: &mut Context<Self>) {
        let (Some(review), Some(draft)) = (&self.review, &self.draft) else {
            return;
        };
        let body = draft.input.read(cx).value();
        if body.trim().is_empty() {
            return;
        }
        review.save(draft.anchor.clone(), &body, cx);
        self.draft = None;
        self.annotate(cx);
        cx.notify();
    }

    pub(super) fn annotate(&self, cx: &mut Context<Self>) {
        let (Some(review), Some(diff)) = (&self.review, &self.inline_diff) else {
            return;
        };
        let changes = cx.weak_entity();
        let notes = review
            .notes(cx)
            .into_iter()
            .filter(|note| Some(&note.anchor.doc) == self.selected.as_ref())
            .map(|note| {
                let side = match note.anchor.side {
                    PatchSide::Old => DiffSide::Original,
                    PatchSide::New => DiffSide::Modified,
                };
                let line = note.anchor.line;
                let source = note.anchor.source.clone();
                let view = cx.new(|_| NoteCard {
                    note,
                    changes: changes.clone(),
                });
                (
                    Annotation {
                        side,
                        line,
                        view: view.into(),
                    },
                    source,
                )
            })
            .collect();
        diff.update(cx, |diff, cx| diff.set_review_annotations(notes, cx));
    }

    fn send_review(&self, destination: Destination, cx: &mut Context<Self>) {
        let Some(workspace) = self.workspace.as_deref() else {
            return;
        };
        let work = Workspace::get(cx);
        if work.switching()
            || work.id() != Some(workspace)
            || work.session_id() != self.session
            || self.draft.is_some()
        {
            return;
        }
        let Some(prompt) = self.review.as_ref().and_then(|review| review.prompt(cx)) else {
            return;
        };
        let target = match destination {
            Destination::Session => chat::ensure_session_chat(cx),
            Destination::Existing(repo, n) => chat::session_tabs(cx)
                .into_iter()
                .find(|tab| tab.repo == repo && tab.n == n)
                .map(|_| {
                    let chat = chat::session(&repo, n, cx);
                    (repo, n, chat)
                }),
            Destination::New => chat::fresh_session_chat(cx),
        };
        let Some((repo, n, chat)) = target else {
            return;
        };
        if chat.read(cx).owned_by(workspace, &self.session)
            && chat.update(cx, |chat, cx| chat.send(prompt, cx))
        {
            chat::foreground(repo, n, cx);
        } else {
            Activity::global(cx).update(cx, |a, cx| {
                a.say("This chat could not take the Diff Notes", true, cx)
            });
        }
    }

    pub(super) fn review_footer(&self, w: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.review.as_ref().filter(|_| self.active)?;
        let notes = review.notes(cx);
        let count = notes.len();
        if count == 0 && self.draft.is_none() {
            return None;
        }
        let changes = cx.weak_entity();
        let picker = (count > 0 && self.draft.is_none()).then(|| {
            let new = changes.clone();
            let mut menu = ui::DrawnMenu::default().item("New chat", move |_, cx| {
                new.update(cx, |this, cx| this.send_review(Destination::New, cx))
                    .ok();
            });
            for tab in chat::session_tabs(cx) {
                let changes = changes.clone();
                let title = tab
                    .chat
                    .as_ref()
                    .and_then(|chat| chat.read(cx).topic(cx))
                    .map_or_else(|| "Untitled chat".into(), util::first_line);
                let (repo, n) = (tab.repo, tab.n);
                menu = menu
                    .item(title, move |_, cx| {
                        changes
                            .update(cx, |this, cx| {
                                this.send_review(Destination::Existing(repo.clone(), n), cx);
                            })
                            .ok();
                    })
                    .detail(format!("{} · Chat {}", tab.place, n + 1));
            }
            menu.button(
                "room.notes.destination",
                ui::quiet_button("room.notes.choose", "Choose chat…", cx).test_support(),
                w,
                cx,
            )
            .anchor(gpui_kit::Anchor::BottomLeft)
        });
        let list = (count > 0 && self.notes_open && self.draft.is_none()).then(|| {
            div()
                .id("room.notes.list")
                .test_support()
                .max_h(room::DIFF_MIN / 2.)
                .overflow_y_scroll()
                .children(notes.into_iter().enumerate().map(|(i, note)| {
                    NoteCard {
                        note,
                        changes: changes.clone(),
                    }
                    .body(true, cx)
                    .id(("room.notes.row", i))
                    .test_support()
                }))
        });
        let editor = self.draft.as_ref().map(|draft| {
            div()
                .flex()
                .flex_col()
                .gap(space::SM)
                .child(anchor_label(&draft.anchor, true, cx))
                .child(
                    div()
                        .id("room.notes.input")
                        .test_support()
                        .child(Textarea::new(&draft.input)),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap(space::XS)
                        .child(
                            ui::quiet_button("room.notes.cancel", "Cancel", cx)
                                .test_support()
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    this.draft = None;
                                    cx.notify();
                                })),
                        )
                        .child(ui::page::primary(
                            "room.notes.save",
                            "Save note",
                            true,
                            cx,
                            |this, _, cx| this.save_note(cx),
                        )),
                )
        });
        let controls = (count > 0 && self.draft.is_none()).then(|| {
            let label = format!("{count} Diff {}", if count == 1 { "Note" } else { "Notes" });
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(space::XS)
                .child(ui::signal_dot(Signal::Wait, cx))
                .child(
                    ui::quiet_button("room.notes.toggle", label.clone(), cx)
                        .test_support()
                        .aria_label(label)
                        .aria_expanded(self.notes_open)
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.notes_open = !this.notes_open;
                            cx.notify();
                        })),
                )
                .when(self.notes_open, |d| {
                    d.child(
                        ui::quiet_button("room.notes.clear", "Clear", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                if let Some(review) = &this.review {
                                    review.clear(cx);
                                    this.notes_open = false;
                                    this.annotate(cx);
                                    cx.notify();
                                }
                            })),
                    )
                })
                .child(div().flex_1())
                .children(picker)
                .child(ui::page::primary(
                    "room.notes.send",
                    "Send to session chat",
                    true,
                    cx,
                    |this, _, cx| this.send_review(Destination::Session, cx),
                ))
        });
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(space::SM)
                .p(space::MD)
                .border_t_1()
                .border_color(theme(cx).line)
                .bg(theme(cx).card)
                .children(list)
                .children(editor)
                .children(controls),
        )
    }
}

struct NoteCard {
    note: Note,
    changes: WeakEntity<WorkingChanges>,
}

impl NoteCard {
    fn body(&self, checkout: bool, cx: &App) -> Div {
        let edit = self.changes.clone();
        let resolve = self.changes.clone();
        let at = self.note.anchor.clone();
        let resolved = at.clone();
        ui::card(div(), cx)
            .flex()
            .flex_col()
            .gap(space::XS)
            .p(space::SM)
            .child(anchor_label(&at, checkout, cx))
            .child(
                div()
                    .id("room.note.body")
                    .test_support()
                    .aria_label(self.note.body.clone())
                    .text_size(text::SMALL)
                    .child(self.note.body.clone()),
            )
            .child(
                div()
                    .flex()
                    .gap(space::XS)
                    .child(
                        ui::quiet_button("room.note.edit", "Edit", cx)
                            .test_support()
                            .on_hint_click(move |_, w, cx| {
                                edit.update(cx, |this, cx| this.edit_note(at.clone(), w, cx))
                                    .ok();
                            }),
                    )
                    .child(
                        ui::quiet_button("room.note.resolve", "Resolve", cx)
                            .test_support()
                            .on_hint_click(move |_, _, cx| {
                                resolve
                                    .update(cx, |this, cx| {
                                        let editing = this
                                            .draft
                                            .as_ref()
                                            .is_some_and(|draft| draft.anchor == resolved);
                                        if let Some(review) = &this.review
                                            && !editing
                                        {
                                            review.resolve(&resolved, cx);
                                            this.annotate(cx);
                                            cx.notify();
                                        }
                                    })
                                    .ok();
                            }),
                    ),
            )
    }
}

impl Render for NoteCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.body(false, cx)
    }
}

fn anchor_label(anchor: &Anchor, checkout: bool, cx: &App) -> Div {
    let mut label = anchor.location();
    if checkout {
        let repo = Workspace::get(cx).name_of(&anchor.doc.repo);
        label = format!("{repo} · {label}");
    }
    div()
        .font_family(mono(cx))
        .text_size(text::LABEL)
        .text_color(theme(cx).muted)
        .child(label)
}
