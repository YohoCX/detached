//! Commit details panel for the log and MR Commits tab.

use std::rc::Rc;

use detached_core::types;
use gpui_kit::base::{ObservedElement, SelectableText, TestSupportExt};
use gpui_kit::{
    App, ClickEvent, ClipboardItem, Context, Div, FocusHandle, FontWeight, InteractiveElement,
    IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy, SharedString, Stateful,
    StatefulInteractiveElement, Styled, Task, UniformListScrollHandle, Window, div,
    prelude::FluentBuilder, relative,
};

use super::{line, message};
use crate::files::{self, DiffDoc, OnClose};
use crate::util::{self, Status, ago_text, base_name, dir_name, now, status_of, when};
use kernel::calls::{CommitComparison, CommitView, EMPTY_TREE, Scope};
use kernel::workspace::Workspace;
use kit::basis::{Icon, code, column, list, row, small, target, tiny};
use kit::controls::{icon_button, tip};
use kit::fmt::{count, short_sha};
use kit::tokens::{height, radius, space, text};
use kit::{Tone, colors};

const BRANCHES: &str = "Show branches containing this commit";

/// Text that can be selected and copied, labelled with itself.
fn selectable(id: &'static str, s: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    let s = s.into();
    div()
        .id(id)
        .test_support()
        .aria_label(s.clone())
        .child(SelectableText::new("text", s))
}

/// Words with more to say under the pointer.
fn fact(
    id: &'static str,
    label: impl Into<SharedString>,
    more: impl Into<SharedString>,
) -> ObservedElement<Stateful<Div>> {
    let more = more.into();
    div()
        .id(id)
        .test_support()
        .aria_label(label)
        .aria_description(more.clone())
        .min_w_0()
        .tooltip(tip(more))
}

/// Such words that do something when pressed.
fn act(
    id: &'static str,
    label: impl Into<SharedString>,
    more: impl Into<SharedString>,
    cx: &App,
) -> ObservedElement<Stateful<Div>> {
    let (label, over) = (label.into(), colors(cx).hov);
    fact(id, label.clone(), more)
        .role(Role::Button)
        .relative()
        .flex_none()
        .rounded(radius::LETTER)
        .cursor_pointer()
        .hover(move |s| s.bg(over))
        .child(target(None, Some(label)))
}

fn dot() -> impl IntoElement {
    div().flex_none().child(tiny("·").faint())
}

/// Gets a file's diff and whether it takes the focus.
type OnOpen = Rc<dyn Fn(DiffDoc, bool, &mut Window, &mut App)>;

/// The details of one or more commits: the log's side panel and the MR page's Commits tab.
pub struct CommitDetails {
    scope: Scope,
    repo: String,
    /// Newest first.
    shas: Vec<String>,
    comparison: CommitComparison,
    /// None while loading.
    data: Option<Result<Box<CommitView>, String>>,
    /// None until asked for; an Err shows muted: "Searching…" or the error.
    branches: Option<Result<String, String>>,
    sel: Option<usize>,
    focus: FocusHandle,
    scroll: UniformListScrollHandle,
    on_close: Option<OnClose>,
    on_open: Option<OnOpen>,
    load: Task<()>,
}

impl CommitDetails {
    /// Several commits show the changes from the oldest's first parent to the newest.
    pub fn new(repo: String, shas: Vec<String>, cx: &mut Context<Self>) -> Self {
        Self::in_scope(Workspace::get(cx).scope().clone(), repo, shas, false, cx)
    }

    /// One commit compared with the working tree, for Compare with Local.
    pub fn worktree(repo: String, sha: String, cx: &mut Context<Self>) -> Self {
        Self::in_scope(
            Workspace::get(cx).scope().clone(),
            repo,
            vec![sha],
            true,
            cx,
        )
    }

    pub(crate) fn in_scope(
        scope: Scope,
        repo: String,
        shas: Vec<String>,
        worktree: bool,
        cx: &mut Context<Self>,
    ) -> Self {
        let comparison = if worktree {
            CommitComparison::Worktree
        } else {
            CommitComparison::Range
        };
        Self::comparison(scope, repo, shas, comparison, cx)
    }

    pub(super) fn comparison(
        scope: Scope,
        repo: String,
        shas: Vec<String>,
        comparison: CommitComparison,
        cx: &mut Context<Self>,
    ) -> Self {
        let job = scope.commit_details(cx, repo.clone(), shas.clone(), comparison);
        let load = cx.spawn(async move |this, cx| {
            let data = job.await;
            this.update(cx, |this, cx| {
                this.data = Some(data.map_err(|e| e.to_string()));
                cx.notify();
            })
            .ok();
        });
        CommitDetails {
            scope,
            repo,
            shas,
            comparison,
            data: None,
            branches: None,
            sel: None,
            focus: cx.focus_handle(),
            scroll: UniformListScrollHandle::new(),
            on_close: None,
            on_open: None,
            load,
        }
    }

    pub(super) fn with_close(mut self, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(on_close));
        self
    }

    /// Shows a file's diff with `on_open` in place of the panel beside.
    pub(super) fn with_open(
        mut self,
        on_open: impl Fn(DiffDoc, bool, &mut Window, &mut App) + 'static,
    ) -> Self {
        self.on_open = Some(Rc::new(on_open));
        self
    }

    fn close_button(&self) -> Option<impl IntoElement + use<>> {
        let on_close = self.on_close.clone()?;
        let close = icon_button("details.close", Icon::Close, "Close commit details");
        Some(close.on_click(move |_, window, cx| on_close(window, cx)))
    }

    fn title_row(&self, title: impl Into<SharedString>) -> Div {
        row()
            .items_start()
            .child(
                selectable("details.subject", title)
                    .flex_1()
                    .min_w_0()
                    .py(space::XS)
                    .font_weight(FontWeight::MEDIUM),
            )
            .children(self.close_button())
    }

    fn find_branches(&mut self, sha: String, cx: &mut Context<Self>) {
        self.branches = Some(Err("Searching…".into()));
        cx.notify();
        let job = self.scope.branches_containing(cx, self.repo.clone(), sha);
        self.load = cx.spawn(async move |this, cx| {
            let found = match job.await {
                Ok(b) if b.is_empty() => Ok("No branches".into()),
                Ok(b) => Ok(b.join(", ")),
                Err(e) => Err(e.to_string()),
            };
            this.update(cx, |this, cx| {
                this.branches = Some(found);
                cx.notify();
            })
            .ok();
        });
    }

    /// Selects file `i` and shows its diff, which takes focus with `focus`.
    fn open(&mut self, i: usize, focus: bool, w: &mut Window, cx: &mut Context<Self>) {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return;
        }
        let Some(Ok(d)) = &self.data else { return };
        let Some(c) = d.files.get(i) else { return };
        let doc = DiffDoc {
            repo: self.repo.clone(),
            path: c.path.clone(),
            orig_path: c.orig_path.clone(),
            left: d.left.clone(),
            right: d.right.clone(),
        };
        self.sel = Some(i);
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        match self.on_open.clone() {
            Some(on_open) => on_open(doc, focus, w, cx),
            None => files::show_companion_diff(doc, focus, w, cx),
        }
        cx.notify();
    }

    /// Arrows select and show the next or previous file, Enter shows the selected one with focus,
    /// Space opens Quick Look on the selected file.
    fn key(&mut self, key: &str, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if Workspace::get(cx).scope().id() != self.scope.id() {
            return false;
        }
        if key == "space" {
            let Some(Ok(d)) = &self.data else {
                return false;
            };
            if d.files.is_empty() {
                return false;
            }
            let idx = self.sel.unwrap_or(0).min(d.files.len() - 1);
            let repo_name = Workspace::get(cx).name_of(&self.repo).to_string();
            let items: Vec<_> = d
                .files
                .iter()
                .map(|c| crate::shell::popups::QuickLookItem::Diff {
                    doc: DiffDoc {
                        repo: self.repo.clone(),
                        path: c.path.clone(),
                        orig_path: c.orig_path.clone(),
                        left: d.left.clone(),
                        right: d.right.clone(),
                    },
                    repo_name: repo_name.clone(),
                    status: Some(status_of(c)),
                })
                .collect();
            let weak = cx.weak_entity();
            let on_select = std::rc::Rc::new(move |next: usize, _: &mut Window, cx: &mut App| {
                weak.update(cx, |this, cx| {
                    this.sel = Some(next);
                    this.scroll.scroll_to_item(next, ScrollStrategy::Nearest);
                    cx.notify();
                })
                .ok();
            });
            crate::shell::popups::open_quick_look(items, idx, Some(on_select), w, cx);
            return true;
        }
        let n = match &self.data {
            Some(Ok(d)) => d.files.len(),
            _ => 0,
        };
        let (i, focus) = match (key, self.sel) {
            ("down", Some(i)) => (i + 1, false),
            ("up", Some(i)) => (i.saturating_sub(1), false),
            ("down" | "up", None) => (0, false),
            ("enter", Some(i)) => (i, true),
            _ => return false,
        };
        self.open(i.min(n.saturating_sub(1)), focus, w, cx);
        true
    }

    /// The selected range: its count, then the oldest's first parent to the newest.
    fn range(&self, c: &types::CommitDetails) -> Div {
        let (base, title) = if self.comparison == CommitComparison::Between {
            (c.sha.as_str(), "Compare revisions".into())
        } else {
            (
                c.parents.first().map_or(EMPTY_TREE, String::as_str),
                count(self.shas.len(), "commit", "commits"),
            )
        };
        let range = format!("{} → {}", short_sha(base, 10), short_sha(&self.shas[0], 10));
        let words = div()
            .id("details.range")
            .test_support()
            .aria_label(range.clone())
            .child(code(range).dim());
        column()
            .gap(space::XS)
            .child(self.title_row(title))
            .child(words)
    }

    fn commit(&self, c: &types::CommitDetails, cx: &Context<Self>) -> Div {
        let message = c.message.trim();
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        let body = body.trim();
        column()
            .gap(space::XS)
            .child(self.title_row(subject.to_owned()))
            .when(!body.is_empty(), |d| {
                d.child(selectable("details.body", body.to_owned()))
            })
            .child(self.who(c, cx))
            .child(self.links(c, cx))
    }

    /// Its revision, who made it and when.
    fn who(&self, c: &types::CommitDetails, cx: &App) -> impl IntoElement + use<> {
        let person = |(name, email, time): (&String, &String, i64)| {
            format!("{name} <{email}>, {}", when(time))
        };
        let author = (&c.author, &c.author_email, c.author_time);
        let committer = (&c.committer, &c.committer_email, c.committer_time);
        let label = person(author);
        let more = match committer == author {
            true => label.clone(),
            false => format!("Author: {label}\nCommitter: {}", person(committer)),
        };
        let sha = c.sha.clone();
        let revision = act("Commit", sha.clone(), format!("{sha}\nClick to copy"), cx)
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(sha.clone()));
                kernel::activity::say(format!("Copied {}", short_sha(&sha, 8)), false, cx);
            })
            .child(code(short_sha(&c.sha, 10).to_owned()));
        let at = when(c.author_time);
        row()
            .id("details.meta")
            .test_support()
            .gap(space::XS)
            .child(revision)
            .child(dot())
            .child(fact("Author", label, more).child(tiny(c.author.clone()).dim()))
            .child(dot())
            .child(
                fact("details.date", at.clone(), at)
                    .flex_none()
                    .child(tiny(ago_text(c.author_time, now())).dim()),
            )
    }

    /// What it came from and the branches it is in.
    fn links(&self, c: &types::CommitDetails, cx: &Context<Self>) -> impl IntoElement + use<> {
        let shown: Vec<_> = c.parents.iter().map(|p| short_sha(p, 10)).collect();
        let shown = shown.join(" ");
        let id = if c.parents.len() > 1 {
            "Parents"
        } else {
            "Parent"
        };
        let parents = (!c.parents.is_empty()).then(|| {
            row()
                .gap(space::XS)
                .child(div().flex_none().child(tiny(id).faint()))
                .child(fact(id, shown.clone(), c.parents.join("\n")).child(code(shown).dim()))
                .child(dot())
        });
        let branches = match &self.branches {
            None => {
                let sha = c.sha.clone();
                act("Branches", BRANCHES, BRANCHES, cx)
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.find_branches(sha.clone(), cx)),
                    )
                    .child(tiny("Branches…").strong())
            }
            Some(Ok(text) | Err(text)) => fact("Branches", text.clone(), text.clone())
                .flex_1()
                .child(tiny(text.clone()).dim()),
        };
        row()
            .id("details.links")
            .test_support()
            .gap(space::XS)
            .children(parents)
            .child(branches)
    }

    fn file(
        &self,
        i: usize,
        window: &Window,
        cx: &Context<Self>,
    ) -> Option<impl IntoElement + use<>> {
        let Some(Ok(d)) = &self.data else {
            return None;
        };
        let c = d.files.get(i)?;
        let status = status_of(c);
        let more = match &c.orig_path {
            Some(orig) => format!("{orig} → {}", c.path),
            None => c.path.clone(),
        };
        let name = small(base_name(&c.path).to_owned());
        let name = match status {
            Status::Deleted => name.faint(),
            _ => name,
        };
        let picked = self.sel == Some(i);
        let focused = self.focus.is_focused(window);
        let row = line(("details.file", i), &c.path, picked, focused, cx)
            .aria_description(more.clone())
            .tooltip(tip(more))
            .child(
                div()
                    .id("letter")
                    .test_support()
                    .aria_label(util::letter(status))
                    .flex_none()
                    .child(code(util::letter(status)).tone(util::tone(status))),
            )
            .child(
                div()
                    .min_w_0()
                    .when(status == Status::Deleted, |d| d.line_through())
                    .child(name),
            )
            .child(small(dir_name(&c.path).to_owned()).faint())
            .on_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                this.focus.focus(w, cx);
                this.open(i, e.click_count() > 1, w, cx)
            }));
        Some(row)
    }
}

impl Render for CommitDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let root = column()
            .id("details")
            .test_support()
            .size_full()
            .gap_0()
            .text_size(text::small())
            .line_height(height::words());
        let d = match &self.data {
            Some(Ok(d)) => d,
            other => {
                let (text, tone) = match other {
                    Some(Err(e)) => (SharedString::from(e.clone()), Tone::Bad),
                    _ => ("Loading…".into(), Tone::Faint),
                };
                let close = self.close_button();
                return root
                    .children(close.map(|c| row().justify_end().p(space::SM).child(c)))
                    .child(message("details.message", text, tone));
            }
        };
        let info = if self.shas.len() > 1 {
            self.range(&d.commit)
        } else {
            self.commit(&d.commit, cx)
        };
        let n = d.files.len();
        let mut head = count(n, "file", "files");
        if self.comparison == CommitComparison::Worktree {
            head += " changed since, in the working tree";
        }
        let this = cx.entity();
        let files = list("details.rows", n, move |i, window, cx| {
            this.update(cx, |this, cx| {
                div().pr(space::SM).children(this.file(i, window, cx))
            })
        });
        root.child(
            div()
                .id("details.info")
                .test_support()
                .flex_none()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .px(space::MD)
                .py(space::SM)
                .child(info),
        )
        .child(
            div()
                .id("details.head")
                .test_support()
                .aria_label(head.clone())
                .flex_none()
                .px(space::MD)
                .py(space::XS)
                .child(tiny(head).dim().strong()),
        )
        .child(
            column()
                .id("details.files")
                .test_support()
                .track_focus(&self.focus)
                .role(Role::ListBox)
                .flex_1()
                .min_h_0()
                .pl(space::SM)
                .pb(space::SM)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if this.key(&e.keystroke.key, w, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(files.track(&self.scroll)),
        )
    }
}
