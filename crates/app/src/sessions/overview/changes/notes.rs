use std::rc::Rc;

use detached_core::types::DiffSide as PatchSide;
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::input::{Textarea, TextareaState};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    App, AppContext, Context, Div, Entity, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, ParentElement, Render, SharedString, StatefulInteractiveElement, Styled,
    WeakEntity, Window, div,
};
use kernel::activity::Activity;
use kernel::diff_notes::{Anchor, Note};
use kernel::workspace::Workspace;

use super::WorkingChanges;
use crate::files::{Annotation, DiffOptions, DiffSide, OnAdd, Side};
use crate::{chat, util};
use ui::key_hints::HintClick;
use ui::theme::{mono, room, segment};
use ui::{self, Signal, radius, space, text, theme};

pub(super) struct Draft {
    anchor: Anchor,
    input: Entity<TextareaState>,
    return_focus: Option<FocusHandle>,
}

#[derive(Clone)]
pub(super) enum Destination {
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
            hide_header: true,
            ..Default::default()
        }
    }

    fn add_note(&mut self, side: DiffSide, line: u32, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(doc), Some(diff)) = (&self.selected, &self.diff) else {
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
        let return_focus = w.focused(cx);
        let input = cx.new(|cx| {
            TextareaState::new(w, cx)
                .auto_grow(2, 4)
                .placeholder("Write a diff note…")
                .default_value(body)
        });
        input.update(cx, |input, cx| input.focus(w, cx));
        self.draft = Some(Draft {
            anchor,
            input,
            return_focus,
        });
        cx.notify();
    }

    fn save_note(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(review), Some(draft)) = (&self.review, &self.draft) else {
            return;
        };
        let body = draft.input.read(cx).value();
        if body.trim().is_empty() {
            return;
        }
        review.save(draft.anchor.clone(), &body, cx);
        if let Some(focus) = self.draft.take().and_then(|d| d.return_focus) {
            w.focus(&focus, cx);
        }
        self.annotate(cx);
        cx.notify();
    }

    pub(super) fn annotate(&self, cx: &mut Context<Self>) {
        let (Some(review), Some(diff)) = (&self.review, &self.diff) else {
            return;
        };
        let changes = cx.weak_entity();
        let notes = review
            .notes(cx)
            .into_iter()
            .enumerate()
            .filter(|(_, note)| {
                let doc = &note.anchor.doc;
                self.selected.as_ref().is_some_and(|shown| {
                    doc == shown
                        || (doc.left == Side::Head
                            && doc.repo == shown.repo
                            && doc.path == shown.path
                            && doc.orig_path == shown.orig_path
                            && doc.right == shown.right)
                })
            })
            .map(|(i, note)| {
                let side = match note.anchor.side {
                    PatchSide::Old => DiffSide::Original,
                    PatchSide::New => DiffSide::Modified,
                };
                let line = note.anchor.line;
                let source = note.anchor.source.clone();
                let view = cx.new(|_| NoteCard {
                    n: i + 1,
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

    fn send_review(&self, destination: Destination, window: &mut Window, cx: &mut Context<Self>) {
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
            Destination::Session => chat::ensure_session_chat(cx).map(|(.., chat)| chat),
            Destination::Existing(repo, n) => chat::session_tabs(cx)
                .into_iter()
                .find(|tab| tab.repo == repo && tab.n == n)
                .and_then(|_| chat::tab_session(&repo, n, cx)),
            Destination::New => chat::fresh_session_chat(cx).map(|(.., chat)| chat),
        };
        let Some(chat) = target else {
            return;
        };
        let owned = self.session == detached_core::sessions::MAIN
            || chat.read(cx).owned_by(workspace, &self.session);
        if owned && chat.update(cx, |chat, cx| chat.send(prompt, cx)) {
            ui::overlay::close(window, cx);
            chat::show_chat(&chat, cx);
        } else {
            Activity::global(cx).update(cx, |a, cx| {
                a.say("This chat could not take the Diff Notes", true, cx)
            });
        }
    }

    pub(in super::super) fn submit_primary(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.draft.is_some() {
            self.save_note(window, cx);
            return;
        }
        let destination = self
            .notes_destination
            .as_ref()
            .map_or(Destination::Session, |(d, _)| d.clone());
        self.send_review(destination, window, cx);
    }

    pub(super) fn review_footer(&self, w: &mut Window, cx: &mut Context<Self>) -> Option<Div> {
        let review = self.review.as_ref().filter(|_| self.active)?;
        let notes = review.notes(cx);
        let count = notes.len();
        if count == 0 && self.draft.is_none() && self.notes_undo.is_none() {
            return None;
        }
        let changes = cx.weak_entity();
        let picker = (count > 0 && self.draft.is_none()).then(|| {
            let new = changes.clone();
            let mut menu = ui::DrawnMenu::default().item("New chat", move |_, cx| {
                new.update(cx, |this, cx| {
                    this.notes_destination = Some((Destination::New, "New chat".into()));
                    cx.notify();
                })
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
                    .item(title.clone(), move |_, cx| {
                        changes
                            .update(cx, |this, cx| {
                                this.notes_destination =
                                    Some((Destination::Existing(repo.clone(), n), title.clone()));
                                cx.notify();
                            })
                            .ok();
                    })
                    .detail(format!("{} · Chat {}", tab.place, n + 1));
            }
            menu.button(
                "room.notes.destination",
                ui::quiet_button_capped(
                    "room.notes.choose",
                    self.notes_destination
                        .as_ref()
                        .map_or_else(|| "Choose chat…".into(), |(_, title)| title.clone()),
                    room::notes_choose_max(),
                    cx,
                )
                .h(segment::height())
                .test_support(),
                w,
                cx,
            )
            .anchor(gpui_kit::Anchor::BottomLeft)
        });
        let list = (count > 0 && self.notes_open && self.draft.is_none()).then(|| {
            div()
                .id("room.notes.list")
                .test_support()
                .flex()
                .flex_col()
                .gap(space::XS)
                .max_h(room::DIFF_MIN / 2.)
                .overflow_y_scroll()
                .children(notes.iter().enumerate().map(|(i, note)| {
                    NoteCard {
                        n: i + 1,
                        note: note.clone(),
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
                .child(anchor_label(&draft.anchor, cx))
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
                                .on_hint_click(cx.listener(|this, _, w, cx| {
                                    if let Some(focus) =
                                        this.draft.take().and_then(|d| d.return_focus)
                                    {
                                        w.focus(&focus, cx);
                                    }
                                    cx.notify();
                                })),
                        )
                        .child(ui::page::primary(
                            "room.notes.save",
                            "Save note",
                            true,
                            cx,
                            |this, w, cx| this.save_note(w, cx),
                        )),
                )
        });
        let controls = (count > 0 && self.draft.is_none()).then(|| {
            let label = format!(
                "{count} Diff {} queued",
                if count == 1 { "Note" } else { "Notes" }
            );
            let (destination, receiver) = self
                .notes_destination
                .clone()
                .unwrap_or_else(|| (Destination::Session, "conductor".into()));
            let noun = if count == 1 { "note" } else { "notes" };
            let (send, aria) = match destination {
                Destination::New => {
                    let s = format!("Create chat and send {count} {noun}");
                    (s.clone(), s)
                }
                _ => (
                    format!("Send {count} {noun} →"),
                    format!("Send {count} {noun} to {receiver} →"),
                ),
            };
            let mut files = Vec::new();
            for note in &notes {
                if !files.contains(&&note.anchor.doc) {
                    files.push(&note.anchor.doc);
                }
            }
            let (place, place_tip) = match files.as_slice() {
                [doc] => {
                    let repo = Workspace::get(cx).name_of(&doc.repo);
                    let lines = notes.iter().map(|n| format!("L{}", n.anchor.line));
                    let s = format!(
                        "{repo}/{} ({})",
                        doc.path,
                        lines.collect::<Vec<_>>().join(", ")
                    );
                    (s.clone(), SharedString::from(s))
                }
                _ => {
                    let detail = files
                        .iter()
                        .map(|doc| {
                            format!("{}/{}", Workspace::get(cx).name_of(&doc.repo), doc.path)
                        })
                        .collect::<Vec<_>>()
                        .join(", ");
                    (format!("{} files", files.len()), SharedString::from(detail))
                }
            };
            let toggle_tip = place_tip.clone();
            div()
                .flex()
                .min_w_0()
                .items_center()
                .gap(space::SM)
                .child(ui::signal_dot(Signal::Wait, cx))
                .child(
                    ui::quiet_button("room.notes.toggle", label.clone(), cx)
                        .test_support()
                        .h(segment::height())
                        .px(space::XS)
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(theme(cx).fg)
                        .aria_label(label)
                        .aria_description(toggle_tip.clone())
                        .aria_expanded(self.notes_open)
                        .tooltip(move |w, cx| {
                            let tip = toggle_tip.clone();
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(w, cx)
                        })
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.notes_open = !this.notes_open;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("room.notes.place")
                        .test_support()
                        .aria_label(place.clone())
                        .aria_description(place_tip.clone())
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .font_family(mono(cx))
                        .text_size(text::label())
                        .text_color(theme(cx).muted)
                        .tooltip(move |w, cx| {
                            let tip = place_tip.clone();
                            Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                .build(w, cx)
                        })
                        .child(place),
                )
                .child(
                    ui::titled(
                        ui::quiet_button("room.notes.clear", "Clear", cx)
                            .h(segment::height())
                            .px(space::XS),
                        format!("Clear {count} {noun}"),
                    )
                    .test_support()
                    .on_hint_click(cx.listener(|this, _, _, cx| {
                        if let Some(review) = &this.review {
                            this.notes_undo = Some(review.notes(cx));
                            review.clear(cx);
                            this.notes_open = false;
                            this.annotate(cx);
                            cx.notify();
                        }
                    })),
                )
                .children(picker)
                .child(
                    ui::titled(
                        ui::primary_button("room.notes.send", send, cx).h(segment::height()),
                        aria,
                    )
                    .test_support()
                    .on_hint_click(cx.listener(move |this, _, w, cx| {
                        this.send_review(destination.clone(), w, cx)
                    })),
                )
        });
        Some(
            div()
                .flex()
                .flex_none()
                .flex_col()
                .gap(space::SM)
                .px(space::LG)
                .py(space::XS)
                .border_t_1()
                .border_color(theme(cx).line)
                .bg(theme(cx).card)
                .children(list)
                .children(editor)
                .children(controls)
                .children(self.notes_undo.as_ref().map(|notes| {
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap(space::SM)
                        .text_size(text::small())
                        .child(format!("Cleared {} notes", notes.len()))
                        .child(
                            ui::quiet_button("room.notes.undo", "Undo", cx)
                                .test_support()
                                .role(gpui_kit::Role::Button)
                                .tab_index(0)
                                .on_hint_click(cx.listener(|this, _, _, cx| {
                                    if let (Some(review), Some(notes)) =
                                        (&this.review, this.notes_undo.take())
                                    {
                                        review.restore(notes, cx);
                                        this.notes_open = true;
                                        this.annotate(cx);
                                        cx.notify();
                                    }
                                })),
                        )
                })),
        )
    }
}

struct NoteCard {
    n: usize,
    note: Note,
    changes: WeakEntity<WorkingChanges>,
}

impl NoteCard {
    fn body(&self, checkout: bool, cx: &App) -> Div {
        let t = theme(cx);
        let edit = self.changes.clone();
        let resolve = self.changes.clone();
        let at = self.note.anchor.clone();
        let resolved = at.clone();
        let place = if checkout {
            let repo = Workspace::get(cx).name_of(&at.doc.repo);
            format!("{repo} · {}", at.location())
        } else {
            format!("L{}", at.line)
        };
        let tip: SharedString = if checkout {
            format!("Diff Note #{} · {place}", self.n).into()
        } else {
            format!("Diff Note #{} · {}", self.n, at.location()).into()
        };
        let action = |id: &'static str, label: &'static str| {
            ui::quiet_button(id, label, cx)
                .test_support()
                .flex_none()
                .h(room::chip())
                .px(space::XS)
                .text_size(text::label())
                .opacity(0.)
                .group_hover(ui::HOVER, |s| s.opacity(1.))
                .focus_visible(|s| s.opacity(1.).shadow(vec![ui::marker(cx)]))
        };
        div()
            .group(ui::HOVER)
            .flex()
            .flex_col()
            .min_w_0()
            .gap(space::XXS)
            .px(space::SM)
            .py(space::XS)
            .rounded(radius::ITEM)
            .bg(t.card)
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .items_center()
                    .justify_between()
                    .gap(space::SM)
                    .child(
                        div()
                            .id(if checkout {
                                ("room.note.listMeta", self.n)
                            } else {
                                ("room.note.meta", self.n)
                            })
                            .flex()
                            .flex_1()
                            .min_w_0()
                            .items_center()
                            .gap(space::XS)
                            .text_size(text::label())
                            .text_color(t.muted)
                            .tooltip(move |w, cx| {
                                let tip = tip.clone();
                                Tooltip::element(move |_, _| tip.clone().test_text(tip.clone()))
                                    .build(w, cx)
                            })
                            .child(ui::signal_dot(Signal::Wait, cx))
                            .child(
                                div()
                                    .flex_none()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(t.fg)
                                    .child(format!("#{}", self.n)),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .font_family(mono(cx))
                                    .child(format!("· {place}")),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_none()
                            .items_center()
                            .gap(space::XXS)
                            .child(action("room.note.edit", "Edit").on_hint_click(
                                move |_, w, cx| {
                                    edit.update(cx, |this, cx| this.edit_note(at.clone(), w, cx))
                                        .ok();
                                },
                            ))
                            .child(action("room.note.resolve", "Resolve").on_hint_click(
                                move |_, _, cx| {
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
                                },
                            )),
                    ),
            )
            .child(
                div()
                    .id("room.note.body")
                    .test_support()
                    .aria_label(self.note.body.clone())
                    .text_size(text::small())
                    .text_color(t.fg)
                    .child(self.note.body.clone()),
            )
    }
}

impl Render for NoteCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .w_full()
            .min_w_0()
            .px(space::XS)
            .py(space::XXS)
            .child(self.body(false, cx).id("room.note.card").test_support())
    }
}

fn anchor_label(anchor: &Anchor, cx: &App) -> Div {
    let repo = Workspace::get(cx).name_of(&anchor.doc.repo);
    div()
        .font_family(mono(cx))
        .text_size(text::label())
        .text_color(theme(cx).muted)
        .child(format!("{repo} · {}", anchor.location()))
}
