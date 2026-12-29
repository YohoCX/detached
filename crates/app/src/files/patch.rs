//! What the kit's diff shows of a file, followed while the file changes.

use std::rc::Rc;

use detached_core::git::patch::FilePatch;
use detached_core::types::{Content, FileDiff};
use gpui_kit::{App, AppContext, Context, Entity, EventEmitter, SharedString, Task};
use kernel::blocking;
use kernel::calls::Scope;
use kernel::doc::DiffDoc;
use kernel::resource::Interest;
use kit::Tone;
use kit::controls::button;
use kit::diff::{File, Line, Mode, State};
use kit::highlight::Language;
use kit::patterns::{Banner, banner};

use super::content::describe;
use super::lines::{LineChange, count, line_changes, order, starts};

pub(crate) enum Shown {
    Reading,
    Diff,
    /// Why there is no diff to draw.
    Words(SharedString),
}

/// Another text was put in the diff.
pub(crate) struct Landed;

pub(crate) struct Patch {
    scope: Scope,
    pub(crate) doc: Option<DiffDoc>,
    patch: Option<Interest<FilePatch>>,
    /// What `state` shows, by the patch it came from.
    pub(crate) of: Option<FilePatch>,
    pub(crate) shown: Shown,
    /// Why the last reading failed, while an earlier one shows.
    error: Option<SharedString>,
    pub(crate) state: Entity<State>,
    pub(crate) changes: Rc<Vec<LineChange>>,
    /// A new file or a deleted one, which has nothing for the other column.
    pub(crate) whole: bool,
    /// The line to open at in place of the first change.
    at: Option<Line>,
    /// The file whose text is shown, until that of `doc` is read.
    pub(crate) shown_of: Option<DiffDoc>,
    _read: Task<()>,
}

impl EventEmitter<Landed> for Patch {}

fn landed(this: &mut Patch, cx: &mut Context<Patch>) {
    this.landed(cx);
}

/// The lines of a patch before those of the file.
fn head(patch: &str) -> impl Iterator<Item = &str> {
    patch.lines().take_while(|line| !line.starts_with("@@"))
}

fn gone(patch: &str) -> bool {
    head(patch).any(|line| line == "+++ /dev/null")
}

/// Off the UI thread: the text of `patch` as the diff draws it, or why it cannot.
fn read(path: &str, patch: &FilePatch) -> (Result<File, String>, Vec<LineChange>) {
    let language = Language::of_path(path);
    let changes = match patch {
        FilePatch::Patch(text) => line_changes(text),
        _ => vec![],
    };
    let file = match patch {
        FilePatch::Patch(text) if !text.contains("\n@@ ") => Err(match gone(text) {
            true => "An empty file, deleted.".into(),
            false => "A new empty file.".into(),
        }),
        FilePatch::Patch(text) => File::parse(text, language).map_err(|e| e.to_string()),
        FilePatch::Unchanged(text) => Ok(File::unchanged(text, language)),
        FilePatch::Sides(FileDiff {
            right: Content::Conflicted { deleted, .. },
            ..
        }) => Err(match deleted {
            true => "One side changed it and the other deleted it.".into(),
            false => "It has conflicts to resolve.".into(),
        }),
        FilePatch::Sides(sides) => {
            let (what, how) = match (&sides.left, &sides.right) {
                (Content::Missing, Content::Missing) => {
                    return (Err("No file here.".into()), changes);
                }
                (Content::Missing, now) => (now, "new"),
                (was, Content::Missing) => (was, "deleted"),
                (_, now) => (now, "changed"),
            };
            Err(format!("{}, {how}.", describe(what)))
        }
    };
    (file, changes)
}

impl Patch {
    pub(crate) fn new(scope: Scope, cx: &mut Context<Self>) -> Self {
        Self {
            scope,
            doc: None,
            patch: None,
            of: None,
            shown: Shown::Reading,
            error: None,
            state: cx.new(|cx| State::new(Mode::Unified, cx)),
            changes: Rc::default(),
            whole: false,
            at: None,
            shown_of: None,
            _read: Task::ready(()),
        }
    }

    /// Shows `doc` from `at`, or from its first change. The last one stays until this one is read.
    pub(crate) fn show(&mut self, doc: Option<DiffDoc>, at: Option<Line>, cx: &mut Context<Self>) {
        if self.doc == doc && self.at == at {
            return;
        }
        self.patch = doc.as_ref().map(|doc| {
            let patch = super::changes::patch(self.scope.clone(), doc, cx);
            Interest::observe_view(patch, true, landed, cx)
        });
        self.doc = doc;
        self.at = at;
        self.of = None;
        self.error = None;
        self.changes = Rc::default();
        self._read = Task::ready(());
        self.landed(cx);
    }

    /// Both sides have one text, and it was not only renamed.
    pub(crate) fn same_text(&self) -> bool {
        let named = |doc: &DiffDoc| doc.orig_path.as_ref().is_some_and(|was| *was != doc.path);
        matches!(self.of, Some(FilePatch::Unchanged(_))) && !self.doc.as_ref().is_some_and(named)
    }

    /// Whether the right side of the loaded patch is deleted.
    pub(crate) fn is_deleted(&self) -> bool {
        match &self.of {
            Some(FilePatch::Patch(text)) => gone(text),
            Some(FilePatch::Sides(sides)) => matches!(sides.right, Content::Missing),
            _ => false,
        }
    }

    pub(crate) fn split(&self, split: bool, cx: &mut App) {
        let mode = if split && !self.whole {
            Mode::Split
        } else {
            Mode::Unified
        };
        if self.state.read(cx).mode() != mode {
            self.state.update(cx, |state, cx| state.set_mode(mode, cx));
        }
    }

    /// Lines added and removed.
    pub(crate) fn counts(&self) -> (usize, usize) {
        let all = self.changes.iter();
        all.fold((0, 0), |(new, old), c| {
            (new + count(c.new), old + count(c.old))
        })
    }

    pub(crate) fn failed(&self) -> Option<Banner> {
        let (error, patch) = (self.error.clone()?, self.patch.as_ref()?.resource().clone());
        let again = button("diff.again", "Read it again")
            .on_click(move |_, _, cx| patch.update(cx, |patch, cx| patch.refresh(cx)));
        Some(banner("diff.failed", error).tone(Tone::Bad).button(again))
    }

    /// The first line that differs.
    pub(crate) fn first_change(&self) -> Option<Line> {
        starts(&self.changes).first().copied()
    }

    /// Where `line` stands in the new file.
    pub(crate) fn new_line(&self, line: Line) -> usize {
        order(&self.changes, line).0
    }

    /// The change after `at` or before it, round the end.
    pub(crate) fn change_from(&self, at: Option<Line>, forward: bool) -> Option<Line> {
        let at = at.map(|line| order(&self.changes, line));
        let all = starts(&self.changes);
        let key = |line: &&Line| order(&self.changes, **line);
        let to = match forward {
            true => {
                let mut after = all.iter().filter(|line| at.is_none_or(|at| key(line) > at));
                after.next().or(all.first())
            }
            false => {
                let mut before = all.iter().filter(|line| at.is_none_or(|at| key(line) < at));
                before.next_back().or(all.last())
            }
        };
        to.copied()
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
                self.shown_of = self.doc.clone();
            }
            return;
        };
        self.error = loaded.error.clone().map(Into::into);
        if self.of.as_ref() == Some(&patch) {
            self._read = Task::ready(());
            return;
        }
        let path = doc.path.clone();
        let job = blocking::run(cx, move || {
            let read = read(&path, &patch);
            (patch, read)
        });
        self._read = cx.spawn(async move |this, cx| {
            let (patch, (file, changes)) = job.await;
            this.update(cx, |this, cx| this.put(patch, file, changes, cx))
                .ok();
        });
    }

    fn put(
        &mut self,
        patch: FilePatch,
        file: Result<File, String>,
        changes: Vec<LineChange>,
        cx: &mut Context<Self>,
    ) {
        let first = self.of.is_none();
        self.whole = matches!(&patch, FilePatch::Patch(text)
            if gone(text) || head(text).any(|line| line == "--- /dev/null"));
        self.of = Some(patch);
        self.shown_of = self.doc.clone();
        self.changes = Rc::new(changes);
        self.shown = match file {
            Ok(file) => {
                let top = self.state.read(cx).top();
                self.state.update(cx, |state, cx| state.set_file(file, cx));
                match self.at.or_else(|| self.first_change()) {
                    Some(line) if first => self.scroll_to(line, cx),
                    _ => self.state.update(cx, |state, cx| {
                        if let Some(top) = top.filter(|_| !first) {
                            state.scroll_to(top, cx);
                        }
                    }),
                }
                Shown::Diff
            }
            Err(why) => Shown::Words(why.into()),
        };
        cx.emit(Landed);
        cx.notify();
    }

    /// Brings `line` near the top, with some of what is before it.
    pub(crate) fn scroll_to(&self, line: Line, cx: &mut Context<Self>) {
        let from = Line::new(line.side, line.number.saturating_sub(4).max(1));
        self.state.update(cx, |state, cx| state.scroll_to(from, cx));
    }
}
