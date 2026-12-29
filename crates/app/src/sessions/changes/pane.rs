//! One file's diff in Changes, with the notes written on its lines.

use detached_core::git::patch::FilePatch;
use detached_core::types::DiffSide;
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, EventEmitter, FocusHandle, Focusable,
    InteractiveElement, IntoElement, ParentElement, Render, Role, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Window, div,
};
use kernel::diff_notes::Review;
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::workspace::Workspace;
use kit::basis::{Icon, column, on_escape, row, small};
use kit::controls::{AreaState, FieldEvent, button, field, go_on, icon_button, tip};
use kit::diff::{Line, Side, diff};
use kit::patterns::empty;
use kit::tokens::{height, space};

use super::notes::{self, Anchor, Note};
use crate::actions::{self, Registration};
use crate::files::{Landed, Patch, Pictures, Shown};
use crate::keymap;
use crate::panel;

/// The note being written; the mission has it as it stands in the field.
struct Draft {
    review: Review,
    anchor: Anchor,
    /// What stood there when the field was opened.
    before: String,
    line: Line,
    words: Entity<AreaState>,
    _events: Subscription,
}

pub(super) struct Pane {
    patch: Entity<Patch>,
    pictures: Option<Pictures>,
    deleted: bool,
    /// The change one walked to.
    at: Option<Line>,
    hovered: Option<Line>,
    draft: Option<Draft>,
    _actions: Vec<Registration>,
    _patch: [Subscription; 2],
}

impl EventEmitter<Landed> for Pane {}

impl Pane {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let patch = cx.new(|cx| Patch::new(Workspace::get(cx).scope().clone(), cx));
        Self {
            _patch: [
                cx.observe(&patch, |_, _, cx| cx.notify()),
                cx.subscribe(&patch, |this, _, _: &Landed, cx| this.landed(cx)),
            ],
            patch,
            pictures: None,
            deleted: false,
            at: None,
            hovered: None,
            draft: None,
            _actions: Vec::new(),
        }
    }

    fn register(cx: &mut Context<Self>) -> Vec<Registration> {
        let this = cx.weak_entity();
        let step = move |forward| {
            let this = this.clone();
            move |_: &mut Window, cx: &mut App| {
                this.update(cx, |pane, cx| pane.step(forward, cx)).ok();
            }
        };
        let ok = cx.weak_entity();
        let can_step = move |cx: &App| ok.upgrade().is_some_and(|p| p.read(cx).can_step(cx));
        vec![
            actions::register_when(cx, "diff.next", can_step.clone(), step(true)),
            actions::register_when(cx, "diff.prev", can_step, step(false)),
        ]
    }

    pub fn show(&mut self, doc: Option<DiffDoc>, deleted: bool, cx: &mut Context<Self>) {
        self.deleted = deleted;
        if self.patch.read(cx).doc != doc {
            (self.draft, self.pictures, self.at) = (None, None, None);
            (self.patch).update(cx, |patch, cx| patch.show(doc, None, cx));
        }
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        let patch = self.patch.read(cx);
        let read = patch.doc.clone().zip(patch.of.clone());
        let scope = Workspace::get(cx).scope().clone();
        self.pictures = read.and_then(|(doc, of)| Pictures::of(&scope, &doc, &of, cx));
        cx.emit(Landed);
        cx.notify();
    }

    pub fn shown<'a>(&self, cx: &'a App) -> Option<&'a DiffDoc> {
        let patch = self.patch.read(cx);
        patch.of.as_ref()?;
        patch.shown_of.as_ref()
    }

    pub fn has_diff(&self, cx: &App) -> bool {
        matches!(self.patch.read(cx).shown, Shown::Diff)
    }

    fn can_step(&self, cx: &App) -> bool {
        let patch = self.patch.read(cx);
        matches!(patch.shown, Shown::Diff) && !patch.changes.is_empty()
    }

    /// Goes to the next change of the file or to the one before.
    fn step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if !self.has_diff(cx) {
            return;
        }
        let patch = self.patch.read(cx);
        let picked = patch.state.read(cx).selected_lines().map(|(from, _)| from);
        let at = picked.or(self.at).or_else(|| patch.first_change());
        self.at = patch.change_from(at, forward);
        if let Some(line) = self.at {
            self.patch.update(cx, |patch, cx| {
                (patch.state).update(cx, |state, cx| state.clear_selection(cx));
                patch.scroll_to(line, cx);
            });
        }
    }

    /// What has the keyboard of the diff, unless there is none.
    pub fn text(&self, cx: &App) -> Option<FocusHandle> {
        let patch = self.patch.read(cx);
        matches!(patch.shown, Shown::Diff).then(|| patch.state.focus_handle(cx))
    }

    /// Two sides, unless the file is new or gone and one of them would be empty.
    pub fn split(&self, split: bool, cx: &mut App) {
        (self.patch).update(cx, |patch, cx| patch.split(split, cx));
    }

    fn anchor(&self, line: Line, cx: &App) -> Option<Anchor> {
        let side = match line.side {
            Side::Old => DiffSide::Old,
            Side::New => DiffSide::New,
        };
        let number = u32::try_from(line.number).ok()?;
        let patch = self.patch.read(cx);
        let source = patch.of.as_ref()?.line(side.clone(), number)?;
        Some(Anchor {
            doc: patch.doc.clone()?,
            side,
            line: number,
            source: source.into(),
        })
    }

    fn notes(&self, cx: &App) -> Vec<(Line, Note)> {
        let patch = self.patch.read(cx);
        let read = patch.doc.as_ref().zip(patch.of.as_ref());
        read.map_or_else(Vec::new, |(doc, of)| notes::of(doc, of, cx))
    }

    /// Opens the field under `line`, with what was written there before.
    fn write(&mut self, line: Line, window: &mut Window, cx: &mut Context<Self>) {
        let Some(review) = notes::review(cx) else {
            return;
        };
        let there = self.notes(cx).into_iter().find(|(at, _)| *at == line);
        let there = there.map(|(_, note)| (note.anchor, note.body));
        let new = || Some((self.anchor(line, cx)?, String::new()));
        let Some((anchor, before)) = there.or_else(new) else {
            return;
        };
        let words = cx.new(|cx| {
            AreaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("What should change here?")
                .default_value(before.clone())
        });
        go_on(&words, window, cx);
        let _events = cx.subscribe_in(&words, window, |this, words, e, window, cx| match e {
            FieldEvent::Change => {
                if let Some(draft) = &this.draft {
                    notes::save(&draft.review, &draft.anchor, &words.read(cx).value(), cx);
                }
            }
            FieldEvent::PressEnter {
                secondary: true, ..
            } => this.close(window, cx),
            _ => {}
        });
        self.draft = Some(Draft {
            review,
            anchor,
            before,
            line,
            words,
            _events,
        });
        cx.notify();
    }

    fn focus_lines(&self, window: &mut Window, cx: &mut App) {
        let lines = self.patch.read(cx).state.focus_handle(cx);
        window.focus(&lines, cx);
    }

    /// What is written is a note by now.
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.draft = None;
        self.focus_lines(window, cx);
        cx.notify();
    }

    /// Puts back what stood there before.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(draft) = &self.draft {
            notes::save(&draft.review, &draft.anchor, &draft.before, cx);
        }
        self.close(window, cx);
    }

    fn head(&self, doc: &DiffDoc, cx: &Context<Self>) -> impl IntoElement + use<> {
        let was = doc.orig_path.as_ref().filter(|was| **was != doc.path);
        let place = format!(
            "{} / {}{}",
            Workspace::get(cx).name_of(&doc.repo),
            doc.path.replace('/', " / "),
            was.map_or(String::new(), |was| format!(", was {was}"))
        );
        let patch = self.patch.read(cx);
        let next = patch.doc.as_ref().filter(|next| *next != doc);
        // The buttons are for the file picked last, also while the one before is still shown.
        let picked = next.unwrap_or(doc);
        let at = Location {
            repo: picked.repo.clone(),
            rev: None,
            path: picked.path.clone(),
            line: self.at(cx).filter(|_| next.is_none()),
            doc: None,
        };
        let deleted = self.deleted || (next.is_none() && patch.is_deleted());
        let edit = self.pictures.is_none().then(|| {
            button("changes.edit", "Edit")
                .quiet()
                .icon(Icon::Edit)
                .grey(deleted.then_some("The file is deleted"))
                .on_click(move |_, window, cx| {
                    panel::open_doc(Doc::File(at.clone()), window, cx);
                })
        });
        let whole = picked.clone();
        let reads = next.map(|next| {
            let name = next.path.rsplit('/').next().unwrap_or_default();
            small(format!("Reading {name}…")).faint()
        });
        let same = patch.same_text();
        row()
            .flex_none()
            .h(height::code_head())
            .px(space::SM)
            .justify_between()
            .child(
                div()
                    .id("changes.place")
                    .test_support()
                    .aria_label(place.clone())
                    .flex_1()
                    .min_w_0()
                    .tooltip(tip(place.clone()))
                    .child(small(place).dim().elides_middle()),
            )
            .children(reads)
            .children(same.then(|| small("Only its mode or line endings changed").faint()))
            .children(edit)
            .child(
                icon_button("changes.whole", Icon::External, "Open in a tab of its own").on_click(
                    move |_, window, cx| {
                        panel::open_doc(Doc::Diff(whole.clone()), window, cx);
                    },
                ),
            )
    }

    /// The line to edit: the selected one, else the first that changed.
    fn at(&self, cx: &App) -> Option<u32> {
        let patch = self.patch.read(cx);
        let line = patch.state.read(cx).selected_lines().map(|(from, _)| from);
        let line = line.or_else(|| patch.first_change())?;
        u32::try_from(patch.new_line(line)).ok()
    }

    fn body(&self, doc: &DiffDoc, cx: &Context<Self>) -> AnyElement {
        match &self.patch.read(cx).shown {
            Shown::Reading => empty("Reading the file…").into_any_element(),
            Shown::Words(_) if self.pictures.is_some() => {
                let scope = Workspace::get(cx).scope();
                let pictures = self.pictures.as_ref().map(|p| p.draw(scope, cx));
                div().size_full().children(pictures).into_any_element()
            }
            Shown::Words(words) => {
                let doc = doc.clone();
                let open = button("changes.open", "Open it").on_click(move |_, window, cx| {
                    panel::open_doc(Doc::Diff(doc.clone()), window, cx);
                });
                empty(words.clone()).button(open).into_any_element()
            }
            Shown::Diff => self.lines(doc, cx).into_any_element(),
        }
    }

    fn lines(&self, doc: &DiffDoc, cx: &Context<Self>) -> impl IntoElement + use<> {
        let pane = cx.entity();
        let hovered = self.hovered;
        let mut view = diff(doc.path.clone(), &self.patch.read(cx).state);
        for (line, note) in self.notes(cx) {
            if self.draft.as_ref().is_some_and(|d| d.line == line) {
                continue;
            }
            let pane = pane.clone();
            view = view.note(line, move |_, _| {
                let (pane, anchor) = (pane.clone(), note.anchor.clone());
                notes::written(
                    &note,
                    move |window, cx| {
                        pane.update(cx, |pane, cx| pane.write(line, window, cx));
                    },
                    move |_, cx| notes::drop_note(&anchor, cx),
                )
            });
        }
        if let Some(draft) = &self.draft {
            let (words, pane) = (draft.words.clone(), pane.clone());
            view = view.note(draft.line, move |_, _| writing(&words, &pane));
        }
        let (on, hover) = (pane.clone(), pane);
        view.marker(move |line, _, _| {
            let on = on.clone();
            (hovered == Some(line)).then(|| {
                icon_button(("note", line.number), Icon::Plus, "Write a note")
                    .on_click(move |_, window, cx| {
                        on.update(cx, |pane, cx| pane.write(line, window, cx));
                    })
                    .into_any_element()
            })
        })
        .on_hover(move |line, _, cx| {
            hover.update(cx, |pane, cx| {
                if pane.hovered != line {
                    pane.hovered = line;
                    cx.notify();
                }
            });
        })
    }
}

/// The field of a note with its acts.
fn writing(words: &Entity<AreaState>, pane: &Entity<Pane>) -> impl IntoElement + use<> {
    let (keep, drop, leave) = (pane.clone(), pane.clone(), pane.clone());
    let place = on_escape(column(), move |window, cx| {
        leave.update(cx, |pane, cx| pane.close(window, cx));
        true
    });
    place
        .p(space::SM)
        .gap(space::SM)
        .child(field("changes.note", words, "A note on this line"))
        .child(
            row()
                .justify_end()
                .child(button("changes.note.cancel", "Cancel").quiet().on_click(
                    move |_, window, cx| {
                        drop.update(cx, |pane, cx| pane.cancel(window, cx));
                    },
                ))
                .child(button("changes.note.keep", "Add the note").on_click(
                    move |_, window, cx| {
                        keep.update(cx, |pane, cx| pane.close(window, cx));
                    },
                )),
        )
}

impl Render for Pane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = column().id("changes.diff").size_full().gap_0();
        let Some(next) = self.patch.read(cx).doc.clone() else {
            return pane.test_support();
        };
        if self._actions.is_empty() {
            self._actions = Self::register(cx);
        }
        actions::while_drawn(&self._actions, cx.entity_id(), window, cx);
        let patch = self.patch.read(cx);
        let doc = patch.shown_of.clone().unwrap_or(next);
        let lines = match &patch.of {
            Some(FilePatch::Patch(_)) => {
                let (added, removed) = patch.counts();
                format!(", {added} added, {removed} removed")
            }
            _ => String::new(),
        };
        let pane = if self.has_diff(cx) {
            pane.key_context(keymap::DIFF)
        } else {
            pane
        };
        pane.role(Role::Group)
            .aria_label(SharedString::from(format!("{}{lines}", doc.path)))
            .test_support()
            .child(self.head(&doc, cx))
            .children(self.patch.read(cx).failed())
            .child(div().flex_1().min_h_0().child(self.body(&doc, cx)))
    }
}
