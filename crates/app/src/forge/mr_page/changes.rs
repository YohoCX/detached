//! The Changes tab: the request's files, and the picked one's diff with the threads on its lines.

use std::mem;
use std::rc::Rc;

use detached_core::types::{self, FileChange, Hunk, MrAction, MrState, Side};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, AppContext, Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    StatefulInteractiveElement, Styled, Task, Window, div, prelude::FluentBuilder, px, relative,
};
use kernel::calls::{ForgeRead, ForgeView, MrComparison};
use ui::key_hints::HintClick;
use ui::{self, Edge, radius, text, theme};

use super::super::mr::{is_gitlab, links};
use super::super::thread::{DraftKey, Thread};
use super::super::{labelled, note};
use super::{MrPage, Refs, Tab, muted, views};
use crate::files::{Annotation, DiffDoc, DiffOptions, DiffSide, DiffView};
use crate::util::{base_name, dir_name, status_of};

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
            self._hunks = cx.spawn(async move |_, cx| match ranges.await {
                Ok(h) => *hunks.borrow_mut() = h,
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
            Rc::new(
                move |side, line, other, window: &mut Window, cx: &mut App| {
                    page.update(cx, |p, cx| p.add_draft(side, line, other, window, cx))
                        .ok();
                },
            ) as _
        });
        let hunks = self.hunks.clone();
        let commentable = (!is_gitlab(m))
            .then(|| Rc::new(move |side, line| in_hunks(&hunks.borrow(), side, line)) as _);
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
        side: DiffSide,
        line: u32,
        other: Option<u32>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (Some(m), Refs::Ready(r), Some(f)) = (&self.mr, &self.refs, &self.file) else {
            return;
        };
        let start = line_comment(
            is_gitlab(m),
            f,
            [&r.base, &r.start, &r.head],
            side,
            line,
            other,
        );
        let queueable = !is_gitlab(m)
            && self
                .pending_review
                .as_ref()
                .is_none_or(|r| !r.attempted && r.matches(m));
        let page = cx.weak_entity();
        let key = DraftKey::Line {
            path: f.path.clone(),
            head: r.head.clone(),
            original: side == DiffSide::Original,
            line,
        };
        let saved = self.discussion_drafts.get(&key).cloned();
        let view = cx.new(|cx| Thread::draft(page, start, queueable, key, saved, window, cx));
        self.draft = Some((side, line, view));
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
            .collect();
        let at: Vec<_> = on.iter().filter_map(|t| t.position.clone()).collect();
        self.zones = views(mem::take(&mut self.zones), on, true, &links, cx);
        let mut notes: Vec<_> = (at.into_iter().zip(&self.zones))
            .map(|(p, v)| Annotation {
                side: match p.side {
                    types::DiffSide::Old => DiffSide::Original,
                    types::DiffSide::New => DiffSide::Modified,
                },
                line: p.line,
                view: v.clone().into(),
            })
            .collect();
        if !moved {
            notes.extend(self.draft.as_ref().map(|(side, line, v)| Annotation {
                side: *side,
                line: *line,
                view: v.clone().into(),
            }));
        }
        diff.update(cx, |d, cx| d.set_annotations(notes, cx));
        cx.notify();
    }

    pub(super) fn changes(
        &self,
        r: &MrComparison,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let count = |f: &FileChange| {
            if r.moved {
                return 0;
            }
            let on = |v: &Entity<Thread>| v.read(cx).thread().is_some_and(|t| on_file(t, f));
            self.threads.iter().filter(|v| on(v)).count()
        };
        let rows: Vec<_> = r
            .files
            .iter()
            .enumerate()
            .map(|(i, f)| {
                let on = self.file.as_ref().is_some_and(|x| x.path == f.path);
                let tip = match &f.orig_path {
                    Some(o) => format!("{o} → {}", f.path),
                    None => f.path.clone(),
                };
                let n = count(f);
                let picked = f.clone();
                ui::row(("file", i), on, cx)
                    .test_support()
                    .aria_label(f.path.clone())
                    .aria_selected(on)
                    .h(ui::theme::control::height())
                    .mx(ui::space::SM)
                    .whitespace_nowrap()
                    .tooltip(ui::tooltip::for_text(tip))
                    .on_hint_click(cx.listener(move |this, _, _, cx| this.pick(picked.clone(), cx)))
                    .child(ui::status(status_of(f), cx))
                    .child(
                        div()
                            .min_w_0()
                            .max_w(relative(0.7))
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(base_name(&f.path).to_string()),
                    )
                    .child(
                        muted(dir_name(&f.path).to_string(), cx)
                            .flex_1()
                            .min_w_0()
                            .truncate(),
                    )
                    .when(n > 0, |d| {
                        let tip = format!("{n} comment threads");
                        d.child(
                            labelled("count", n.to_string())
                                .flex()
                                .flex_none()
                                .justify_center()
                                .min_w(px(18.))
                                .px(ui::space::SM)
                                .rounded(radius::PILL)
                                .bg(t.selected)
                                .text_color(t.accent)
                                .text_size(text::label())
                                .font_weight(FontWeight::SEMIBOLD)
                                .tooltip(ui::tooltip::for_text(tip))
                                .child(n.to_string()),
                        )
                    })
            })
            .collect();
        let n = r.files.len();
        let head = format!("{n} {}", if n == 1 { "file" } else { "files" });
        let files = div()
            .id("mr.files")
            .size_full()
            .pb(ui::space::SM)
            .overflow_y_scroll()
            .child(
                labelled("mr.files_head", head.clone())
                    .px(ui::space::XL)
                    .pt(ui::space::MD)
                    .pb(ui::space::SM)
                    .text_size(text::label())
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(t.muted)
                    .child(head.to_uppercase()),
            )
            .when_some(self.pending_review.as_ref(), |d, pending| {
                d.child(
                    div().px(ui::space::SM).child(
                        ui::button(
                            "mr.review.open",
                            format!("Review ({})", pending.comments.len()),
                            cx,
                        )
                        .test_support()
                        .on_hint_click(cx.listener(
                            |this, _, window, cx| {
                                this.set_tab(Tab::Overview, window, cx);
                            },
                        )),
                    ),
                )
            })
            .children(rows);
        let diff = match &self.diff {
            Some(d) => d.clone().into_any_element(),
            None => note("mr.no_file", "Select a file", t.muted),
        };
        div()
            .flex()
            .size_full()
            .child(
                ui::pane("mr.files", Edge::Right, 280., 180., 700.)
                    .named("Merge request files divider")
                    .border_r_1()
                    .border_color(t.line)
                    .child(files),
            )
            .child(div().id("mr.diff").flex_1().min_w_0().h_full().child(diff))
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
fn in_hunks(hunks: &[Hunk], side: DiffSide, line: u32) -> bool {
    hunks.iter().any(|h| {
        let (start, n) = match side {
            DiffSide::Original => (h.old_start, h.old_lines),
            DiffSide::Modified => (h.new_start, h.new_lines),
        };
        (start..start + n).contains(&line)
    })
}

/// What a draft's text becomes: GitLab names both lines of an unchanged line, GitHub only the
/// clicked side.
fn line_comment(
    gitlab: bool,
    f: &FileChange,
    revision: [&str; 3],
    side: DiffSide,
    line: u32,
    other: Option<u32>,
) -> impl Fn(String) -> MrAction + 'static {
    let other = other.filter(|_| gitlab);
    let (old_line, new_line) = match side {
        DiffSide::Original => (Some(line), other),
        DiffSide::Modified => (other, Some(line)),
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
        let (left, right) = (DiffSide::Original, DiffSide::Modified);

        let readme = hunks("README.md", None);
        let got = [20, 6, 7].map(|l| in_hunks(&readme, right, l));
        assert_eq!(got, [false, true, false]);
        let renamed = hunks("src/new.ts", Some("src/old.ts"));
        let got = [(right, 2), (left, 2), (left, 8), (right, 9)];
        assert_eq!(
            got.map(|(s, l)| in_hunks(&renamed, s, l)),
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
            line_comment(gitlab, f, ["base", "start", "head"], side, line, other)("Hi".into())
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
        let (left, right) = (DiffSide::Original, DiffSide::Modified);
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
