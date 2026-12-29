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
use super::lines::{LineChange, change_order, line_changes, line_counts, order, start_of};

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
    /// Error from the latest reload while `of` stays readable.
    pub(crate) error: Option<SharedString>,
    pub(crate) state: Entity<State>,
    pub(crate) changes: Rc<Vec<LineChange>>,
    pub(crate) counts: Option<(usize, usize)>,
    /// A new file or a deleted one, which has nothing for the other column.
    pub(crate) whole: bool,
    /// The line to open at in place of the first change.
    at: Option<Line>,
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

struct Read {
    file: Result<File, String>,
    changes: Vec<LineChange>,
    counts: Option<(usize, usize)>,
}

/// Off the UI thread: the text of `patch` as the diff draws it, or why it cannot.
fn read(path: &str, patch: &FilePatch) -> Read {
    let language = Language::of_path(path);
    let changes = match patch {
        FilePatch::Patch(text) => line_changes(text),
        _ => vec![],
    };
    let counts = matches!(patch, FilePatch::Patch(_)).then(|| line_counts(&changes));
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
                    return Read {
                        file: Err("No file here.".into()),
                        changes,
                        counts,
                    };
                }
                (Content::Missing, now) => (now, "new"),
                (was, Content::Missing) => (was, "deleted"),
                (_, now) => (now, "changed"),
            };
            Err(format!("{}, {how}.", describe(what)))
        }
    };
    Read {
        file,
        changes,
        counts,
    }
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
            counts: None,
            whole: false,
            at: None,
            _read: Task::ready(()),
        }
    }

    /// Shows `doc` from `at`, or from its first change. The last one stays until this one is read.
    pub(crate) fn show(&mut self, doc: Option<DiffDoc>, at: Option<Line>, cx: &mut Context<Self>) {
        if self.doc == doc && self.at == at {
            return;
        }
        if self.doc != doc && !matches!(self.shown, Shown::Diff) {
            self.shown = Shown::Reading;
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
        self.counts = None;
        self._read = Task::ready(());
        self.landed(cx);
    }

    /// Both sides have one text, and it was not only renamed.
    pub(crate) fn same_text(&self) -> bool {
        let named = |doc: &DiffDoc| doc.orig_path.as_ref().is_some_and(|was| *was != doc.path);
        matches!(self.of, Some(FilePatch::Unchanged(_))) && !self.doc.as_ref().is_some_and(named)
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

    /// Banner for a reload error that keeps the last-seen diff readable underneath.
    pub(crate) fn reload_error(
        patch: &Entity<Self>,
        id: &'static str,
        retry: &'static str,
        cx: &App,
    ) -> Option<Banner> {
        let p = patch.read(cx);
        let (error, resource) = (p.error.clone()?, p.patch.as_ref()?.resource().clone());
        let again = button(retry, "Read it again")
            .on_click(move |_, _, cx| resource.update(cx, |r, cx| r.refresh(cx)));
        Some(banner(id, error).tone(Tone::Bad).button(again))
    }

    /// The first line that differs.
    pub(crate) fn first_change(&self) -> Option<Line> {
        self.changes.first().map(start_of)
    }

    /// The change after `at` or before it, round the end.
    pub(crate) fn change_from(&self, at: Option<Line>, forward: bool) -> Option<Line> {
        let all = &self.changes;
        if all.is_empty() {
            return None;
        }
        let Some(at) = at.map(|line| order(all, line)) else {
            return Some(start_of(if forward { &all[0] } else { all.last()? }));
        };
        let ix = match forward {
            true => {
                let i = all.partition_point(|c| change_order(c) <= at);
                if i < all.len() { i } else { 0 }
            }
            false => all
                .partition_point(|c| change_order(c) < at)
                .checked_sub(1)
                .unwrap_or(all.len() - 1),
        };
        Some(start_of(&all[ix]))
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
            self._read = Task::ready(());
            if let Some(error) = &loaded.error {
                self.of = None;
                self.changes = Rc::default();
                self.counts = None;
                self.whole = false;
                self.error = None;
                self.shown = Shown::Words(error.clone().into());
                cx.emit(Landed);
            }
            return;
        };
        self.error = loaded.error.clone().map(SharedString::from);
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
            let (patch, read) = job.await;
            this.update(cx, |this, cx| this.put(patch, read, cx)).ok();
        });
    }

    fn put(&mut self, patch: FilePatch, read: Read, cx: &mut Context<Self>) {
        let first = self.of.is_none();
        self.whole = matches!(&patch, FilePatch::Patch(text)
            if gone(text) || head(text).any(|line| line == "--- /dev/null"));
        self.of = Some(patch);
        self.changes = Rc::new(read.changes);
        self.counts = read.counts;
        self.shown = match read.file {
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

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier, RwLock};

    use detached_core::git::testutil::Sandbox;
    use futures::StreamExt;
    use futures::channel::mpsc;
    use gpui_kit::TestAppContext;
    use kernel::workspace::Workspace;

    use super::*;
    use crate::files::Side;

    #[gpui_kit::test]
    fn a_patch_keeps_a_after_a_b_a_and_shows_reload_errors(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.path("repo");
        std::fs::create_dir(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.commit(&repo, "a.txt", "base\n", "init");
        std::fs::write(repo.join("a.txt"), "A\n").unwrap();
        let Sandbox { dir, state } = sb;

        cx.executor().allow_parking();
        let (tx, mut rx) = mpsc::unbounded();
        let (patch, res, _sub) = cx.update(|cx| {
            gpui_kit::init(cx);
            kernel::ui_state::init(dir.path(), cx);
            kernel::init(Arc::new(state), cx);
            let scope = Workspace::get(cx).scope().clone();
            let doc = DiffDoc {
                repo: repo.display().to_string(),
                path: "a.txt".into(),
                orig_path: None,
                left: Side::Head,
                right: Side::Worktree,
            };
            let res = super::super::changes::patch(scope.clone(), &doc, cx);
            let patch = cx.new(|cx| Patch::new(scope, cx));
            let sub = cx.subscribe(&patch, move |_, _: &Landed, _| {
                let _ = tx.unbounded_send(());
            });
            patch.update(cx, |p, cx| p.show(Some(doc), None, cx));
            (patch, res, sub)
        });

        cx.foreground_executor().block_test(rx.next()).unwrap();
        kernel::wait_until(cx, kernel::settings::Settings::ready);
        cx.run_until_parked();
        let a = cx.read(|cx| {
            let p = patch.read(cx);
            assert!(matches!(p.shown, Shown::Diff));
            p.of.clone().unwrap()
        });
        let b = FilePatch::Unchanged("B\n".into());

        let ready = Arc::new(Barrier::new(blocking::THREADS + 1));
        let gate = Arc::new(RwLock::new(()));
        let held = gate.write().unwrap();
        let blocked: Vec<_> = (0..blocking::THREADS)
            .map(|_| {
                let (ready, gate) = (ready.clone(), gate.clone());
                cx.update(|cx| {
                    blocking::run(cx, move || {
                        ready.wait();
                        drop(gate.read().unwrap());
                    })
                })
            })
            .collect();
        ready.wait();

        for next in [b, a.clone()] {
            cx.update(|cx| {
                res.update(cx, |r, cx| {
                    r.value = Some(next);
                    r.error = None;
                    cx.notify();
                });
            });
            cx.run_until_parked();
        }

        let drained = Arc::new(Barrier::new(blocking::THREADS + 1));
        let drain: Vec<_> = (0..blocking::THREADS)
            .map(|_| {
                let drained = drained.clone();
                cx.update(|cx| blocking::run(cx, move || _ = drained.wait()))
            })
            .collect();
        drop(held);
        drained.wait();
        for task in blocked.into_iter().chain(drain) {
            cx.foreground_executor().block_test(task);
        }
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| patch.read(cx).of.clone()),
            Some(a.clone()),
            "in-flight B read overwrote A after A -> B -> A"
        );

        while rx.try_recv().is_ok() {}
        cx.update(|cx| {
            res.update(cx, |r, cx| {
                r.value = Some(a.clone());
                r.error = Some("disk failed".into());
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let p = patch.read(cx);
            assert!(
                matches!(p.shown, Shown::Diff),
                "last-seen diff should stay readable on reload error"
            );
            assert_eq!(p.of.as_ref(), Some(&a));
            assert_eq!(
                p.error.as_deref(),
                Some("disk failed"),
                "reload error should surface over stale diff"
            );
        });

        cx.update(|cx| {
            res.update(cx, |r, cx| {
                r.value = None;
                r.error = Some("disk failed".into());
                cx.notify();
            });
        });
        cx.run_until_parked();
        cx.read(|cx| {
            let p = patch.read(cx);
            assert!(
                matches!(&p.shown, Shown::Words(w) if w.as_ref() == "disk failed"),
                "missing-value error should replace the diff"
            );
            assert!(p.of.is_none());
            assert!(p.error.is_none());
        });
        assert!(
            rx.try_recv().is_ok(),
            "Landed should fire when error clears stale state so stale pictures clear"
        );
    }
}
