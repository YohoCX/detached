//! The Changes tab: the request's files, and the picked one's diff with the threads on its lines.

use std::mem;
use std::rc::Rc;

use detached_core::types::{self, FileChange, Hunk, MrAction, MrState, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div,
};
use kernel::calls::{ForgeRead, ForgeView, MrComparison};
use kit::basis::{Icon, column, filter_keys, row as line, small, tiny};
use kit::controls::{button, search, tip};
use kit::diff::{Line, Side as Half};
use kit::patterns::empty;
use kit::tokens::{ICON_SMALL, height, space};

use super::super::mr::{is_gitlab, links};
use super::super::thread::{Thread, line_key};
use super::{MrPage, Refs, Tab, views, words};
use crate::files::{self, Annotation, DiffDoc, DiffOptions, DiffView};
use crate::util::{MANY, fuzzy};

impl MrPage {
    /// Shows `f`'s diff; on GitHub its hunks load meanwhile.
    pub(super) fn pick(&mut self, f: FileChange, cx: &mut Context<Self>) {
        let (Some(m), Refs::Ready(r)) = (&self.mr, &self.refs) else {
            return;
        };
        if self.file.as_ref() == Some(&f) && self.diff.is_some() {
            return;
        }
        self.hunks = Rc::default();
        self._hunks = Task::ready(());
        if !is_gitlab(m) {
            let doc = DiffDoc {
                repo: self.repo.clone(),
                path: f.path.clone(),
                orig_path: f.orig_path.clone(),
                left: Side::Rev {
                    rev: r.base.clone(),
                },
                right: Side::Rev {
                    rev: r.head.clone(),
                },
            };
            let ranges =
                self.scope
                    .forge_read(
                        cx,
                        self.repo.clone(),
                        ForgeRead::Hunks(doc),
                        |view| match view {
                            ForgeView::Hunks(hunks) => Some(hunks),
                            _ => None,
                        },
                    );
            let hunks = self.hunks.clone();
            self._hunks = cx.spawn(async move |this, cx| match ranges.await {
                Ok(h) => {
                    *hunks.borrow_mut() = h;
                    _ = this.update(cx, |this, cx| {
                        if let Some(diff) = &this.diff {
                            diff.update(cx, |_, cx| cx.notify());
                        }
                    });
                }
                Err(e) => cx.update(|cx| kernel::activity::say(e.to_string(), true, cx)),
            });
        }
        (self.file, self.draft) = (Some(f), None);
        self.mount_diff(cx);
    }

    /// Makes the diff of the picked file while Changes shows, else drops it.
    pub(super) fn mount_diff(&mut self, cx: &mut Context<Self>) {
        self.diff = None;
        let (Some(m), Refs::Ready(r), Some(f), Tab::Changes) =
            (&self.mr, &self.refs, &self.file, self.tab)
        else {
            return self.annotate(cx);
        };
        let doc = DiffDoc {
            repo: self.repo.clone(),
            path: f.path.clone(),
            orig_path: f.orig_path.clone(),
            left: Side::Rev {
                rev: r.base.clone(),
            },
            right: Side::Rev {
                rev: r.head.clone(),
            },
        };
        let page = cx.weak_entity();
        let on_add = (!self.read_only && !r.moved && m.state == MrState::Open).then(|| {
            Rc::new(move |line, other, window: &mut Window, cx: &mut App| {
                page.update(cx, |p, cx| p.add_draft(line, other, window, cx))
                    .ok();
            }) as _
        });
        let hunks = self.hunks.clone();
        let commentable =
            (!is_gitlab(m)).then(|| Rc::new(move |line| in_hunks(&hunks.borrow(), line)) as _);
        let options = DiffOptions {
            on_add,
            commentable,
            ..DiffOptions::default()
        };
        let scope = self.scope.clone();
        self.diff = Some(cx.new(|cx| DiffView::in_scope(scope, doc, options, cx)));
        self.annotate(cx);
    }

    fn add_draft(
        &mut self,
        line: Line,
        other: Option<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(m), Refs::Ready(r), Some(f)) = (&self.mr, &self.refs, &self.file) else {
            return;
        };
        let start = line_comment(is_gitlab(m), f, [&r.base, &r.start, &r.head], line, other);
        let queueable = !is_gitlab(m) && self.pending_review.as_ref().is_none_or(|r| r.matches(m));
        let page = cx.weak_entity();
        let key = line_key(&f.path, line.side == Half::Old, line.number);
        let kept = (self.drafts.clone(), key);
        let view = cx.new(|cx| Thread::draft(page, start, queueable, kept, window, cx));
        self.draft = Some((line, view));
        self.annotate(cx);
    }

    pub(in crate::forge) fn drop_draft(&mut self, cx: &mut Context<Self>) {
        self.draft = None;
        self.annotate(cx);
    }

    /// Hands the diff a view per thread on the file, then the draft.
    pub(super) fn annotate(&mut self, cx: &mut Context<Self>) {
        let (Some(m), Some(f), Some(diff)) = (&self.mr, &self.file, self.diff.clone()) else {
            self.zones.clear();
            return cx.notify();
        };
        let links = links(m);
        let moved = matches!(&self.refs, Refs::Ready(r) if r.moved);
        let on: Vec<_> = self
            .threads
            .iter()
            .filter(|_| !moved)
            .filter_map(|v| v.read(cx).thread().filter(|t| on_file(t, f)).cloned())
            .filter(|t| t.position.as_ref().is_some_and(|p| p.line > 0))
            .collect();
        let at: Vec<_> = on.iter().filter_map(|t| t.position.clone()).collect();
        self.zones = views(
            mem::take(&mut self.zones),
            on,
            true,
            &links,
            &self.drafts,
            cx,
        );
        let mut notes: Vec<_> = (at.into_iter().zip(&self.zones))
            .map(|(p, v)| Annotation {
                line: Line::new(
                    match p.side {
                        types::DiffSide::Old => Half::Old,
                        types::DiffSide::New => Half::New,
                    },
                    p.line as usize,
                ),
                view: v.clone().into(),
            })
            .collect();
        if !moved {
            notes.extend(self.draft.as_ref().map(|(line, v)| Annotation {
                line: *line,
                view: v.clone().into(),
            }));
        }
        diff.update(cx, |d, cx| d.set_annotations(notes, cx));
        cx.notify();
    }

    /// The files that the list is narrowed to.
    fn found<'a>(&self, r: &'a MrComparison, cx: &App) -> Vec<&'a FileChange> {
        let typed = self.find.read(cx).value();
        let found = fuzzy::filter(&r.files, &typed, |f| &f.path);
        found.into_iter().map(|hit| hit.item).collect()
    }

    pub(super) fn pick_found(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Refs::Ready(r) = &self.refs else {
            return;
        };
        let shown = self.found(r, cx);
        let kept = self
            .file
            .as_ref()
            .is_some_and(|f| shown.iter().any(|x| x.path == f.path));
        if !kept && let Some(first) = shown.first().copied().cloned() {
            self.pick(first, cx);
        }
        window.focus(&self.list, cx);
    }

    pub(super) fn changes(&self, r: &MrComparison, cx: &mut Context<Self>) -> AnyElement {
        if r.files.is_empty() {
            return words("mr.no_files", "It changes no files.");
        }
        let count = |f: &FileChange| {
            let on = |v: &&Entity<Thread>| v.read(cx).thread().is_some_and(|t| on_file(t, f));
            let threads = self.threads.iter().filter(|_| !r.moved);
            threads.filter(on).count()
        };
        let shown = self.found(r, cx);
        let rows = shown.iter().enumerate().map(|(i, f)| {
            let (n, picked) = (count(f), (*f).clone());
            let row = files::changed_row(("file", i), f)
                .picked(self.file.as_ref().is_some_and(|x| x.path == f.path))
                .on_click(cx.listener(move |this, _, window, cx| {
                    window.focus(&this.list, cx);
                    this.pick(picked.clone(), cx);
                }));
            if n == 0 {
                return row;
            }
            let threads = kit::fmt::count(n, "comment thread", "comment threads");
            row.trailing(
                line()
                    .id("count")
                    .test_support()
                    .aria_label(n.to_string())
                    .gap(space::XS)
                    .tooltip(tip(threads))
                    .child(Icon::Chat.size(ICON_SMALL))
                    .child(tiny(n.to_string())),
            )
        });
        let head = kit::fmt::count(r.files.len(), "file", "files");
        let review = self.pending_review.as_ref().map(|pending| {
            button(
                "mr.review.open",
                format!("Review ({})", pending.comments.len()),
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.set_tab(Tab::Overview, window, cx);
            }))
        });
        let head = line()
            .id("mr.files_head")
            .test_support()
            .aria_label(head.clone())
            .min_h(height::control())
            .px(space::SM)
            .justify_between()
            .child(small(head).dim())
            .children(review);
        let looks = !self.find.read(cx).value().is_empty();
        let find = (looks || r.files.len() > MANY).then(|| {
            let find = search("mr.find", &self.find, files::FIND, cx);
            div().p(space::XS).child(find)
        });
        let none = shown
            .is_empty()
            .then(|| empty("No changed file has these words.").id("mr.files_none"));
        let head = column().gap_0().child(head).children(find).children(none);
        let at = (self.file.as_ref())
            .and_then(|f| shown.iter().position(|x| x.path == f.path))
            .unwrap_or(0);
        let go = |this: &mut Self, to: usize, cx: &mut Context<Self>| {
            if let Refs::Ready(r) = &this.refs
                && let Some(file) = this.found(r, cx).get(to).copied().cloned()
            {
                this.pick(file, cx);
            }
        };
        let diff = div().id("mr.diff").size_full().min_w_0();
        let diff = diff.children(self.diff.clone());
        let body = self.beside("mr.files", (head, rows.collect()), (at, go), diff, cx);
        filter_keys(
            div().size_full().min_h_0().min_w_0().child(body),
            &self.find,
            &self.list,
        )
        .into_any_element()
    }
}

/// A thread still on `f`, under its new or old name.
fn on_file(t: &types::Thread, f: &FileChange) -> bool {
    let at = |p: &String| *p == f.path || f.orig_path.as_ref() == Some(p);
    t.position
        .as_ref()
        .is_some_and(|p| !p.outdated && at(&p.path))
}

/// GitHub takes line comments only inside the PR diff's hunks.
fn in_hunks(hunks: &[Hunk], line: Line) -> bool {
    hunks.iter().any(|h| {
        let (start, n) = match line.side {
            Half::Old => (h.old_start, h.old_lines),
            Half::New => (h.new_start, h.new_lines),
        };
        (start..start + n).contains(&(line.number as u32))
    })
}

/// What a draft's text becomes: GitLab names both lines of an unchanged line, GitHub only the
/// clicked side.
fn line_comment(
    gitlab: bool,
    f: &FileChange,
    revision: [&str; 3],
    line: Line,
    other: Option<usize>,
) -> impl Fn(String) -> MrAction + 'static {
    let other = other.filter(|_| gitlab).map(|n| n as u32);
    let number = Some(line.number as u32);
    let (old_line, new_line) = match line.side {
        Half::Old => (number, other),
        Half::New => (other, number),
    };
    let path = f.path.clone();
    let old_path = f.orig_path.clone().unwrap_or_else(|| path.clone());
    let [base, start, head] = revision.map(str::to_owned);
    move |body| MrAction::LineComment {
        body,
        path: path.clone(),
        old_path: old_path.clone(),
        old_line,
        new_line,
        base_sha: base.clone(),
        start_sha: start.clone(),
        head_sha: head.clone(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;

    use super::*;

    fn change(path: &str, orig_path: Option<&str>) -> FileChange {
        FileChange {
            path: path.into(),
            orig_path: orig_path.map(Into::into),
            index: if orig_path.is_some() { 'R' } else { 'M' },
            worktree: '.',
            conflicted: false,
        }
    }

    /// `line 1` to `line <n>`, line `at` reading `text`.
    fn lines(n: u32, at: u32, text: &str) -> String {
        let line = |i| match i == at {
            true => format!("{text}\n"),
            false => format!("line {i}\n"),
        };
        (1..=n).map(line).collect()
    }

    #[test]
    fn github_takes_line_comments_inside_the_pr_hunks_only() {
        // The forge fixture: README line 3 changed, src/old.ts renamed to src/new.ts with line 10 changed.
        let sb = Sandbox::new();
        let repo = sb.path("app");
        fs::create_dir_all(repo.join("src")).unwrap();
        sb.git(&repo, &["init", "-q"]);
        fs::write(repo.join("src/old.ts"), lines(10, 0, "")).unwrap();
        sb.git(&repo, &["add", "src"]);
        let base = sb.commit(&repo, "README.md", &lines(30, 0, ""), "initial");
        sb.git(&repo, &["mv", "src/old.ts", "src/new.ts"]);
        fs::write(repo.join("src/new.ts"), lines(10, 10, "line 10 changed")).unwrap();
        sb.git(&repo, &["add", "src"]);
        let readme = lines(30, 3, "line 3 changed");
        let head = sb.commit(&repo, "README.md", &readme, "feature work");
        let r = repo.display().to_string();
        let hunks = |path, orig| api::hunk_ranges(&sb.state, &r, &base, &head, path, orig).unwrap();
        let (left, right) = (Half::Old, Half::New);

        let readme = hunks("README.md", None);
        let got = [20, 6, 7].map(|n| in_hunks(&readme, Line::new(right, n)));
        assert_eq!(got, [false, true, false]);
        let renamed = hunks("src/new.ts", Some("src/old.ts"));
        let got = [(right, 2), (left, 2), (left, 8), (right, 9)];
        assert_eq!(
            got.map(|(side, n)| in_hunks(&renamed, Line::new(side, n))),
            [false, false, true, true]
        );
    }

    #[test]
    fn a_draft_names_both_lines_of_an_unchanged_line_on_gitlab_only() {
        let (readme, renamed) = (
            change("README.md", None),
            change("src/new.ts", Some("src/old.ts")),
        );
        let sent = |gitlab, f, side, line, other| {
            line_comment(
                gitlab,
                f,
                ["base", "start", "head"],
                Line::new(side, line),
                other,
            )("Hi".into())
        };
        let lc = |path: &str, old_path: &str, old_line, new_line| MrAction::LineComment {
            body: "Hi".into(),
            path: path.into(),
            old_path: old_path.into(),
            old_line,
            new_line,
            base_sha: "base".into(),
            start_sha: "start".into(),
            head_sha: "head".into(),
        };
        let (left, right) = (Half::Old, Half::New);
        let changed = sent(true, &readme, right, 3, None);
        assert_eq!(changed, lc("README.md", "README.md", None, Some(3)));
        let unchanged = sent(true, &readme, left, 5, Some(5));
        assert_eq!(unchanged, lc("README.md", "README.md", Some(5), Some(5)));
        let right_9 = sent(false, &renamed, right, 9, Some(9));
        assert_eq!(right_9, lc("src/new.ts", "src/old.ts", None, Some(9)));
        let left_8 = sent(false, &renamed, left, 8, Some(8));
        assert_eq!(left_8, lc("src/new.ts", "src/old.ts", Some(8), None));
    }

    #[test]
    fn a_thread_counts_on_its_file_by_either_name_unless_outdated() {
        let thread = |path: &str, outdated| types::Thread {
            id: "1".into(),
            resolvable: false,
            resolved: false,
            replyable: false,
            reply_to: String::new(),
            position: Some(types::Position {
                path: path.into(),
                side: types::DiffSide::New,
                line: 1,
                outdated,
            }),
            notes: vec![],
            more: false,
        };
        let renamed = change("src/new.ts", Some("src/old.ts"));
        let on = [
            thread("src/new.ts", false),
            thread("src/old.ts", false),
            thread("src/new.ts", true),
            thread("README.md", false),
        ];
        assert_eq!(
            on.map(|t| on_file(&t, &renamed)),
            [true, true, false, false]
        );
    }
}
