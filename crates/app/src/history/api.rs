//! What other verticals call to show commits.

use std::ops::Range;
use std::rc::Rc;

use detached_core::types;
use gpui_kit::base::{ObservedElement, SelectableText, TestSupportExt, TestTextExt};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, FocusHandle, FontWeight,
    InteractiveElement, IntoElement, KeyDownEvent, ParentElement, Render, Role, ScrollStrategy,
    SharedString, Stateful, StatefulInteractiveElement, Styled, Task, UniformListScrollHandle,
    Window, div, prelude::FluentBuilder, relative, uniform_list,
};

use super::message;
use crate::files::{self, DiffDoc};
use crate::util::{self, Status, ago_text, base_name, dir_name, now, status_of, when};
use kernel::activity::Activity;
use kernel::calls::{CommitComparison, CommitView, EMPTY_TREE, Scope};
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, Icon, radius, space, text, theme};

const BRANCHES: &str = "Show branches containing this commit";

fn short(sha: &str) -> &str {
    &sha[..sha.len().min(10)]
}

/// Text that can be selected and copied, labelled with itself.
fn selectable(id: &'static str, s: impl Into<SharedString>) -> ObservedElement<Stateful<Div>> {
    let s = s.into();
    div()
        .id(id)
        .test_support()
        .aria_label(s.clone())
        .child(SelectableText::new("text", s))
}

fn with_tip(
    d: ObservedElement<Stateful<Div>>,
    tip: impl Into<SharedString>,
) -> ObservedElement<Stateful<Div>> {
    let tip = tip.into();
    d.aria_description(tip.clone()).tooltip(move |window, cx| {
        let tip = tip.clone();
        Tooltip::element(move |_, _| tip.clone().test_text(tip.clone())).build(window, cx)
    })
}

type OnClose = Rc<dyn Fn(&mut Window, &mut App)>;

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
            load,
        }
    }

    pub(super) fn with_close(mut self, on_close: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_close = Some(Rc::new(on_close));
        self
    }

    fn close_button(&self, cx: &App) -> Option<impl IntoElement + use<>> {
        let on_close = self.on_close.clone()?;
        Some(
            ui::titled(
                ui::icon_button(
                    "details.close",
                    Icon::Close.size(ui::theme::control::SMALL_ICON),
                    cx,
                ),
                "Close commit details",
            )
            .test_support()
            .on_hint_click(move |_, window, cx| on_close(window, cx)),
        )
    }

    fn title_row(&self, title: impl Into<SharedString>, cx: &App) -> Div {
        div()
            .flex()
            .items_start()
            .gap(space::SM)
            .child(
                selectable("details.subject", title)
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::BOLD)
                    .text_size(text::title()),
            )
            .children(self.close_button(cx))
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
        files::show_companion_diff(doc, focus, w, cx);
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
    fn range(&self, c: &types::CommitDetails, cx: &App) -> Div {
        let (base, title) = if self.comparison == CommitComparison::Between {
            (c.sha.as_str(), "Compare revisions".into())
        } else {
            (
                c.parents.first().map_or(EMPTY_TREE, String::as_str),
                format!("{} commits", self.shas.len()),
            )
        };
        let range = format!("{} → {}", short(base), short(&self.shas[0]));
        div().child(self.title_row(title, cx)).child(
            selectable("details.range", range)
                .font_family(theme::mono(cx))
                .text_size(text::small())
                .text_color(theme(cx).muted),
        )
    }

    fn commit(&self, c: &types::CommitDetails, cx: &Context<Self>) -> Div {
        let t = theme(cx);
        let mono = theme::mono(cx);
        let message = c.message.trim();
        let (subject, body) = message.split_once('\n').unwrap_or((message, ""));
        let body = body.trim();
        let person = |(name, email, time): (&String, &String, i64)| {
            format!("{name} <{email}>, {}", when(time))
        };
        let author = (&c.author, &c.author_email, c.author_time);
        let committer = (&c.committer, &c.committer_email, c.committer_time);
        let author_label = person(author);
        let author_tip: SharedString = if committer != author {
            format!("Author: {author_label}\nCommitter: {}", person(committer)).into()
        } else {
            author_label.clone().into()
        };
        let exact_time = when(c.author_time);
        let rel_time = ago_text(c.author_time, now());
        let full_sha = c.sha.clone();
        let sha_tip: SharedString = format!("{full_sha}\nClick to copy").into();
        let commit = with_tip(
            div()
                .id("Commit")
                .test_support()
                .role(Role::Button)
                .aria_label(full_sha.clone())
                .flex_none()
                .px(space::XXS)
                .rounded(radius::BADGE)
                .font_family(mono.clone())
                .text_color(t.fg)
                .cursor_pointer()
                .hover(|s| s.bg(t.hover))
                .on_hint_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(full_sha.clone()));
                    Activity::global(cx)
                        .update(cx, |a, cx| a.say(format!("Copied {full_sha}"), false, cx));
                })
                .child(short(&c.sha).to_string()),
            sha_tip,
        );
        let author_el = with_tip(
            div()
                .id("Author")
                .test_support()
                .aria_label(author_label)
                .min_w_0()
                .truncate()
                .text_color(t.fg)
                .child(c.author.clone()),
            author_tip,
        );
        let date_el = with_tip(
            div()
                .id("details.date")
                .test_support()
                .aria_label(exact_time.clone())
                .flex_none()
                .child(rel_time),
            exact_time,
        );
        let sep = || div().flex_none().child("·");
        let meta_line = div()
            .id("details.meta")
            .test_support()
            .flex()
            .items_center()
            .gap(space::XS)
            .min_w_0()
            .whitespace_nowrap()
            .child(commit)
            .child(sep())
            .child(author_el)
            .child(sep())
            .child(date_el);
        let parents: Vec<_> = c.parents.iter().map(|p| short(p)).collect();
        let parent_id = if parents.len() > 1 {
            "Parents"
        } else {
            "Parent"
        };
        let parents_el = (!parents.is_empty()).then(|| {
            let shown = parents.join(" ");
            let tip: SharedString = c.parents.join("\n").into();
            div()
                .flex()
                .items_center()
                .gap(space::XS)
                .when(parents.len() == 1, |d| d.flex_none())
                .when(parents.len() > 1, |d| d.min_w_0())
                .whitespace_nowrap()
                .child(div().flex_none().child(parent_id))
                .child(with_tip(
                    div()
                        .id(parent_id)
                        .test_support()
                        .aria_label(shown.clone())
                        .min_w_0()
                        .truncate()
                        .font_family(mono)
                        .child(shown),
                    tip,
                ))
        });
        let branches: AnyElement = match &self.branches {
            None => {
                let sha = c.sha.clone();
                with_tip(
                    div()
                        .id("Branches")
                        .test_support()
                        .role(Role::Button)
                        .aria_label(BRANCHES)
                        .flex_none()
                        .text_color(t.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .cursor_pointer()
                        .on_hint_click(
                            cx.listener(move |this, _, _, cx| this.find_branches(sha.clone(), cx)),
                        )
                        .child("Branches…"),
                    BRANCHES,
                )
                .into_any_element()
            }
            Some(Ok(text) | Err(text)) => with_tip(
                div()
                    .id("Branches")
                    .test_support()
                    .aria_label(text.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(text.clone()),
                text.clone(),
            )
            .into_any_element(),
        };
        let links_line = div()
            .id("details.links")
            .test_support()
            .flex()
            .items_center()
            .gap(space::XS)
            .min_w_0()
            .whitespace_nowrap()
            .when_some(parents_el, |d, parents| d.child(parents).child(sep()))
            .child(branches);
        let fields = div()
            .flex()
            .flex_col()
            .gap(space::XXS)
            .mt(space::SM)
            .text_size(text::small())
            .text_color(t.muted)
            .child(meta_line)
            .child(links_line);
        div()
            .child(self.title_row(subject.to_string(), cx))
            .when(!body.is_empty(), |d| {
                d.child(selectable("details.body", body.to_string()).mt(space::XS))
            })
            .child(fields)
    }

    fn rows(
        &self,
        range: Range<usize>,
        window: &Window,
        cx: &Context<Self>,
    ) -> Vec<impl IntoElement + use<>> {
        let Some(Ok(d)) = &self.data else {
            return vec![];
        };
        let t = theme(cx);
        let focused = self.focus.is_focused(window);
        d.files[range.clone()]
            .iter()
            .zip(range)
            .map(|(c, i)| {
                let status = status_of(c);
                let tip: SharedString = match &c.orig_path {
                    Some(orig) => format!("{orig} → {}", c.path).into(),
                    None => c.path.clone().into(),
                };
                let on = self.sel == Some(i);
                ui::list_row(("details.file", i), on, focused, cx)
                    .test_support()
                    .role(Role::ListBoxOption)
                    .aria_label(c.path.clone())
                    .aria_description(tip.clone())
                    .aria_selected(on)
                    .h(ui::theme::control::height())
                    .px(space::MD)
                    .whitespace_nowrap()
                    .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    .child(
                        ui::status(status, cx)
                            .id("letter")
                            .test_support()
                            .aria_label(util::letter(status)),
                    )
                    .child(
                        div()
                            .font_weight(FontWeight::SEMIBOLD)
                            .when(status == Status::Deleted, |d| {
                                d.line_through().text_color(t.muted)
                            })
                            .child(base_name(&c.path).to_string()),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .truncate()
                            .text_color(t.muted)
                            .child(dir_name(&c.path).to_string()),
                    )
                    .on_hint_click(cx.listener(move |this, e: &ClickEvent, w, cx| {
                        this.open(i, e.click_count() > 1, w, cx)
                    }))
            })
            .collect()
    }
}

impl Render for CommitDetails {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let root = div()
            .id("details")
            .test_support()
            .flex()
            .flex_col()
            .size_full()
            .min_w_0();
        let d = match &self.data {
            Some(Ok(d)) => d,
            other => {
                let (text, color) = match other {
                    Some(Err(e)) => (SharedString::from(e.clone()), t.error),
                    _ => (SharedString::from("Loading…"), t.muted),
                };
                return root
                    .when_some(self.close_button(cx), |r, close| {
                        r.child(div().flex().justify_end().p(space::MD).child(close))
                    })
                    .child(message("details.message", text, color));
            }
        };
        let info = if self.shas.len() > 1 {
            self.range(&d.commit, cx)
        } else {
            self.commit(&d.commit, cx)
        };
        let n = d.files.len();
        let mut head = format!("{n} file{}", if n == 1 { "" } else { "s" });
        if self.comparison == CommitComparison::Worktree {
            head += " changed since, in the working tree";
        }
        let list = cx.processor(|this, range, window, cx| this.rows(range, window, cx));
        root.child(
            div()
                .id("details.info")
                .test_support()
                .flex_none()
                .max_h(relative(0.5))
                .overflow_y_scroll()
                .p(space::MD)
                .border_b_1()
                .border_color(t.line)
                .child(info),
        )
        .child(
            div()
                .id("details.head")
                .test_support()
                .aria_label(head.clone())
                .flex_none()
                .px(space::MD)
                .py(space::SM)
                .text_size(text::label())
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(t.muted)
                .child(head.to_uppercase()),
        )
        .child(
            div()
                .id("details.files")
                .test_support()
                .track_focus(&self.focus)
                .role(Role::ListBox)
                .flex()
                .flex_1()
                .min_h_0()
                .pb(space::SM)
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, w, cx| {
                    if this.key(&e.keystroke.key, w, cx) {
                        cx.stop_propagation();
                    }
                }))
                .child(
                    uniform_list("details.rows", n, list)
                        .track_scroll(&self.scroll)
                        .flex_1()
                        .px(space::SM),
                ),
        )
    }
}
