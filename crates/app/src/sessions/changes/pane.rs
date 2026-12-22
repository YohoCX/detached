//! One file's diff in Changes, with the notes written on its lines.

use detached_core::git::patch::FilePatch;
use detached_core::types::{Content, DiffSide, FileDiff};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, Focusable, InteractiveElement, IntoElement,
    ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div,
};
use kernel::doc::{DiffDoc, Doc, Location};
use kernel::resource::Interest;
use kit::basis::{Icon, column, row, small};
use kit::controls::{AreaState, FieldEvent, button, field, icon_button};
use kit::diff::{File, Line, Mode, Side, State, diff};
use kit::highlight::Language;
use kit::patterns::empty;
use kit::tokens::{height, space};

use super::notes::{self, Anchor};
use crate::{files, panel};

enum Shown {
    Reading,
    Diff,
    /// Why there is no diff to draw.
    Words(SharedString),
}

struct Draft {
    anchor: Anchor,
    line: Line,
    words: Entity<AreaState>,
    _events: Subscription,
}

pub(super) struct Pane {
    doc: Option<DiffDoc>,
    patch: Option<Interest<FilePatch>>,
    /// What `state` shows, by the patch it came from.
    of: Option<FilePatch>,
    shown: Shown,
    state: Entity<State>,
    hovered: Option<Line>,
    draft: Option<Draft>,
}

fn landed(this: &mut Pane, cx: &mut Context<Pane>) {
    this.landed(cx);
}

/// The first line that differs.
fn first_change(patch: &str) -> Option<Line> {
    let (mut old, mut new) = (1, 1);
    let body = patch.lines().skip_while(|l| !l.starts_with("@@")).skip(1);
    for line in body {
        match line.as_bytes().first() {
            Some(b'-') => return Some(Line::new(Side::Old, old)),
            Some(b'+') => return Some(Line::new(Side::New, new)),
            _ => (old, new) = (old + 1, new + 1),
        }
    }
    None
}

fn content(side: &Content) -> &'static str {
    match side {
        Content::Binary => "a binary file",
        Content::TooLarge { .. } => "too large to show",
        Content::Missing => "not there",
        Content::Submodule { .. } => "a submodule",
        _ => "text",
    }
}

impl Pane {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            doc: None,
            patch: None,
            of: None,
            shown: Shown::Reading,
            state: cx.new(|cx| State::new(Mode::Unified, cx)),
            hovered: None,
            draft: None,
        }
    }

    pub fn show(&mut self, doc: Option<DiffDoc>, cx: &mut Context<Self>) {
        if self.doc == doc {
            return;
        }
        self.patch = (doc.as_ref())
            .map(|doc| Interest::observe_view(files::patch(cx, doc), true, landed, cx));
        self.doc = doc;
        self.of = None;
        self.shown = Shown::Reading;
        self.draft = None;
        self.landed(cx);
    }

    pub fn split(&self, split: bool, cx: &mut App) {
        let mode = if split { Mode::Split } else { Mode::Unified };
        if self.state.read(cx).mode() != mode {
            self.state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
    }

    fn landed(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let (Some(doc), Some(patch)) = (&self.doc, &self.patch) else {
            return;
        };
        let Some(loaded) = patch.loaded(cx) else {
            return;
        };
        let Some(patch) = loaded.value.clone() else {
            if let Some(error) = &loaded.error {
                self.shown = Shown::Words(error.clone().into());
            }
            return;
        };
        if self.of.as_ref() == Some(&patch) {
            return;
        }
        let first = self.of.is_none();
        let language = Language::of_path(&doc.path);
        let file = match &patch {
            FilePatch::Patch(text) => File::parse(text, language).map_err(|e| e.to_string()),
            FilePatch::Unchanged(text) => Ok(File::unchanged(text, language)),
            FilePatch::Sides(FileDiff {
                right: Content::Conflicted { .. },
                ..
            }) => Err("It has conflicts to resolve.".into()),
            FilePatch::Sides(sides) => {
                let (left, right) = (content(&sides.left), content(&sides.right));
                Err(format!("Before it was {left}, now it is {right}."))
            }
        };
        self.shown = match file {
            Ok(file) => {
                let to = match &patch {
                    FilePatch::Patch(text) if first => first_change(text),
                    _ => None,
                };
                self.state.update(cx, |state, cx| {
                    state.set_file(file, cx);
                    if let Some(line) = to {
                        // Some of what is before a change shows too.
                        let from = Line::new(line.side, line.number.saturating_sub(4).max(1));
                        state.scroll_to(from, cx);
                    }
                });
                Shown::Diff
            }
            Err(why) => Shown::Words(why.into()),
        };
        self.of = Some(patch);
    }

    fn anchor(&self, line: Line) -> Option<Anchor> {
        let side = match line.side {
            Side::Old => DiffSide::Old,
            Side::New => DiffSide::New,
        };
        let number = u32::try_from(line.number).ok()?;
        let source = self.of.as_ref()?.line(side.clone(), number)?;
        Some(Anchor {
            doc: self.doc.clone()?,
            side,
            line: number,
            source: source.into(),
        })
    }

    /// Opens the field under `line`, with what was written there before.
    fn write(&mut self, line: Line, window: &mut Window, cx: &mut Context<Self>) {
        let Some(anchor) = self.anchor(line) else {
            return;
        };
        self.keep(cx);
        let before = notes::on(&anchor, cx).map_or_else(String::new, |note| note.body);
        let words = cx.new(|cx| {
            AreaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("What should change here?")
                .default_value(before)
        });
        words.update(cx, |words, cx| words.focus(window, cx));
        let _events = cx.subscribe_in(&words, window, |this, _, e: &FieldEvent, window, cx| {
            if let FieldEvent::PressEnter {
                secondary: true, ..
            } = e
            {
                this.keep(cx);
                window.focus(&this.state.focus_handle(cx), cx);
            }
        });
        self.draft = Some(Draft {
            anchor,
            line,
            words,
            _events,
        });
        cx.notify();
    }

    /// Keeps what is written as a note; nothing written takes the note away.
    fn keep(&mut self, cx: &mut Context<Self>) {
        if let Some(draft) = self.draft.take() {
            let words = draft.words.read(cx).value();
            notes::save(draft.anchor, &words, cx);
        }
        cx.notify();
    }

    fn head(&self, doc: &DiffDoc, cx: &Context<Self>) -> impl IntoElement + use<> {
        let name = doc.path.rsplit('/').next().unwrap_or(&doc.path).to_owned();
        let at = Location {
            repo: doc.repo.clone(),
            rev: None,
            path: doc.path.clone(),
            line: self.at(cx),
            doc: None,
        };
        let whole = doc.clone();
        row()
            .flex_none()
            .h(height::code_head())
            .px(space::SM)
            .justify_between()
            .child(div().flex_1().min_w_0().child(small(name).strong()))
            .child(
                button("changes.edit", "Edit")
                    .quiet()
                    .icon(Icon::Edit)
                    .on_click(move |_, window, cx| {
                        panel::open_doc(Doc::File(at.clone()), window, cx);
                    }),
            )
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
        let line = self.state.read(cx).selected_lines().map(|(from, _)| from);
        let line = line.or_else(|| match self.of.as_ref()? {
            FilePatch::Patch(text) => first_change(text),
            _ => None,
        })?;
        u32::try_from(line.number).ok()
    }

    fn body(&self, doc: &DiffDoc, cx: &Context<Self>) -> AnyElement {
        match &self.shown {
            Shown::Reading => empty("Reading the file…").into_any_element(),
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
        let mut view = diff(doc.path.clone(), &self.state);
        for (line, note) in notes::of(doc, cx) {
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
    let (keep, leave) = (pane.clone(), pane.clone());
    column()
        .p(space::SM)
        .gap(space::SM)
        .child(field("changes.note", words, "A note on this line"))
        .child(
            row()
                .justify_end()
                .child(
                    button("changes.note.cancel", "Cancel")
                        .quiet()
                        .on_click(move |_, _, cx| {
                            leave.update(cx, |pane, cx| {
                                pane.draft = None;
                                cx.notify();
                            });
                        }),
                )
                .child(
                    button("changes.note.keep", "Add the note")
                        .on_click(move |_, _, cx| keep.update(cx, Pane::keep)),
                ),
        )
}

/// What a reader of the screen hears of a diff.
fn counted(patch: &str) -> String {
    let body = patch.lines().skip_while(|line| !line.starts_with("@@"));
    let (mut added, mut removed) = (0, 0);
    for line in body {
        added += usize::from(line.starts_with('+'));
        removed += usize::from(line.starts_with('-'));
    }
    format!(", {added} added, {removed} removed")
}

impl Render for Pane {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let pane = column().id("changes.diff").size_full().gap_0();
        let Some(doc) = self.doc.clone() else {
            return pane.test_support();
        };
        let lines = match &self.of {
            Some(FilePatch::Patch(text)) => counted(text),
            _ => String::new(),
        };
        pane.role(Role::Group)
            .aria_label(SharedString::from(format!("{}{lines}", doc.path)))
            .test_support()
            .child(self.head(&doc, cx))
            .child(div().flex_1().min_h_0().child(self.body(&doc, cx)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_opens_at_its_first_change() {
        let at = |patch: &str| first_change(patch).map(|l| (l.side, l.number));
        let head = "--- a/f\n+++ b/f\n@@ -1,3 +1,3 @@\n";
        assert_eq!(at(&format!("{head} a\n-b\n+c\n")), Some((Side::Old, 2)));
        assert_eq!(at(&format!("{head} a\n b\n+c\n")), Some((Side::New, 3)));
        assert_eq!(at(&format!("{head} a\n")), None);
    }
}
