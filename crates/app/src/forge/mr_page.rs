//! One merge request: its head and its tabs.

mod changes;
mod commits;
mod head;
mod overview;
mod review;

use std::cell::RefCell;
use std::collections::HashMap;
use std::mem;
use std::rc::Rc;

use detached_core::error::Result;
use detached_core::types::{self, FileChange, Hunk, MergeRequest, MrAction, MrState};
use gpui_kit::base::TestSupportExt;
use gpui_kit::component::input::{InputEvent, TextareaState};
use gpui_kit::{
    App, AppContext, Context, Div, Entity, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Subscription, Task, Window, div,
};

use super::merge::MergeWidget;
use super::mr::{bare_title, links};
use super::thread::{DraftKey, Thread};
use super::{Pipelines, action_notice, labeled, labelled, note};
use crate::files::{DiffSide, DiffView, Links, markdown_options};
use crate::history::CommitDetails;
use kernel::activity::{Activity, Level};
use kernel::calls::{ForgeEdit, MrComparison, MrDetail, Scope};
use kernel::forge;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::markdown::Markdown;
use review::PendingReview;
use ui::key_hints::HintClick;
use ui::page::{self};
use ui::{self, Icon, text, theme, theme::control::SMALL_ICON};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Overview,
    Commits,
    Changes,
    Pipelines,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Overview, "Overview"),
    (Tab::Commits, "Commits"),
    (Tab::Changes, "Changes"),
    (Tab::Pipelines, "Pipelines"),
];

const MOVED: &str = "The source branch moved; line comments are off until you refresh.";

/// The diff's ends and what lies between, resolved on the first visit to Commits or Changes.
enum Refs {
    Unresolved,
    Loading { _task: Task<()> },
    Failed(String),
    Ready(MrComparison),
}

pub struct MrPage {
    pub(super) read_only: bool,
    pub(super) repo: String,
    pub(super) scope: Scope,
    detail: Interest<MrDetail>,
    _detail: Subscription,
    remote: Option<String>,
    pub(super) number: u64,
    tab: Tab,
    pub(super) mr: Option<MergeRequest>,
    error: Option<String>,
    /// The last action's error.
    failure: Option<String>,
    busy: bool,
    /// Close waits for its confirm.
    closing: bool,
    description: Option<Entity<Markdown>>,
    threads: Vec<Entity<Thread>>,
    comment: Entity<Thread>,
    review: Entity<TextareaState>,
    pending_review: Option<PendingReview>,
    review_key: String,
    pub(super) merge: MergeWidget,
    pipelines: Option<Entity<Pipelines>>,
    refs: Refs,
    commit: Option<(String, Entity<CommitDetails>)>,
    file: Option<FileChange>,
    /// On GitHub the PR diff's hunks of the file, which take line comments.
    hunks: Rc<RefCell<Vec<Hunk>>>,
    /// Only while Changes shows, since it takes F7 and Go to Line from the viewer.
    diff: Option<Entity<DiffView>>,
    /// The file's threads under their lines.
    zones: Vec<Entity<Thread>>,
    draft: Option<(DiffSide, u32, Entity<Thread>)>,
    pub(super) discussion_drafts: HashMap<DraftKey, String>,
    jira: crate::jira::JiraKeyCache,
    _hunks: Task<()>,
    _review: Subscription,
}

impl MrPage {
    pub(super) fn matches_remote(&self, cx: &App) -> bool {
        let remote =
            Settings::in_scope(cx, self.scope.id()).and_then(|s| s.mr_remotes.get(&self.repo));
        remote == self.remote.as_ref()
    }

    /// None until the MR loads.
    pub fn title(&self) -> Option<&str> {
        self.mr.as_ref().map(bare_title)
    }

    pub fn raise(&self, cx: &App) {
        if let Some(d) = &self.diff {
            d.read(cx).raise(cx);
        }
    }

    pub fn new(
        repo: String,
        number: u64,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let page = cx.weak_entity();
        let comment = cx.new(|cx| Thread::comment(page, window, cx));
        let scope = Workspace::get(cx).scope().clone();
        let review_key = scope
            .id()
            .ui_key("forge.review", &[&repo, &number.to_string()]);
        let pending_review: Option<PendingReview> = if read_only {
            None
        } else {
            ui_state::get(&review_key, cx)
        };
        let review = cx.new(|cx| {
            let mut text = TextareaState::new(window, cx)
                .rows(2)
                .placeholder("Review summary");
            if let Some(pending) = &pending_review {
                text.set_value(&pending.summary, window, cx);
            }
            text
        });
        let typed = cx.subscribe(&review, |_, _, _: &InputEvent, cx| cx.notify());
        let remote = Settings::in_scope(cx, scope.id())
            .and_then(|s| s.mr_remotes.get(&repo))
            .cloned();
        let detail = forge::mr(cx, scope.clone(), &repo, number);
        let subscription = cx.observe(&detail, |this, entity, cx| {
            let detail = entity.read(cx);
            if detail.value.is_none() && detail.error.is_none() && this.mr.is_some() {
                this.mr = None;
                this.refs = Refs::Unresolved;
                this.merge = MergeWidget::default();
                this.threads.clear();
                (this.file, this.diff, this.draft) = (None, None, None);
            }
            if !detail.loading() {
                let error = detail.error.clone();
                if let Some(MrDetail { mr, threads }) =
                    detail.value.clone().filter(|_| error.is_none())
                {
                    this.set(mr, threads, cx);
                } else if error.is_some() && (this.mr.is_none() || this.scope.is_connected()) {
                    this.error = error;
                    this.merge = MergeWidget::default();
                }
            }
            cx.notify();
        });
        MrPage {
            read_only,
            repo,
            scope,
            detail: Interest::new(detail, cx),
            _detail: subscription,
            remote,
            number,
            tab: Tab::Overview,
            mr: None,
            error: None,
            failure: None,
            busy: false,
            closing: false,
            description: None,
            threads: vec![],
            comment,
            review,
            pending_review,
            review_key,
            merge: MergeWidget::default(),
            pipelines: None,
            refs: Refs::Unresolved,
            commit: None,
            file: None,
            hunks: Rc::default(),
            diff: None,
            zones: vec![],
            draft: None,
            discussion_drafts: HashMap::new(),
            jira: crate::jira::JiraKeyCache::default(),
            _hunks: Task::ready(()),
            _review: typed,
        }
    }

    fn set(&mut self, m: MergeRequest, threads: Vec<types::Thread>, cx: &mut Context<Self>) {
        let changed = self.mr.as_ref().is_none_or(|old| {
            (&old.base_sha, &old.start_sha, &old.head_sha)
                != (&m.base_sha, &m.start_sha, &m.head_sha)
        });
        if changed {
            self.refs = Refs::Unresolved;
        }
        let old = mem::take(&mut self.threads);
        self.threads = views(old, threads, false, &links(&m), cx);
        self.set_mr(m, cx);
        self.error = None;
        self.annotate(cx);
        self.resolve(cx);
    }

    fn set_mr(&mut self, m: MergeRequest, cx: &mut Context<Self>) {
        if self.mr.as_ref().map(|o| &o.description) != Some(&m.description) {
            let (text, links) = (m.description.clone(), links(&m));
            self.description = (!text.trim().is_empty()).then(|| {
                let opts = markdown_options(links, cx);
                cx.new(|cx| Markdown::new(text, opts, cx))
            });
        }
        if m.state != MrState::Open {
            self.merge = MergeWidget::default();
        }
        self.mr = Some(m);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refs = Refs::Unresolved;
        self.detail.refresh(cx);
    }

    fn resolve(&mut self, cx: &mut Context<Self>) {
        let wanted = matches!(self.tab, Tab::Commits | Tab::Changes);
        let wanted = wanted && matches!(self.refs, Refs::Unresolved);
        let Some(m) = self.mr.clone().filter(|_| wanted) else {
            return;
        };
        let done = self
            .scope
            .mr_comparison(cx, self.repo.clone(), m, !self.read_only);
        let task = kernel::spawn_entity(cx, async move |this, cx| {
            let r = done.await;
            this.update(cx, |this, cx| this.resolved(r, cx)).ok();
        });
        self.refs = Refs::Loading { _task: task };
        cx.notify();
    }

    fn resolved(
        &mut self,
        r: Result<(MrComparison, Option<MergeRequest>)>,
        cx: &mut Context<Self>,
    ) {
        let ready = match r {
            Ok((ready, reloaded)) => {
                if let Some(m) = reloaded {
                    self.set_mr(m, cx);
                }
                ready
            }
            Err(e) => {
                let details = e.to_string();
                let summary = detached_core::git::error_summary(&details);
                Activity::global(cx).update(cx, |a, cx| {
                    a.record(
                        Level::Error,
                        format!("Could not load merge request changes: {summary}\n{details}"),
                        cx,
                    );
                });
                self.refs = Refs::Failed(summary);
                (self.file, self.draft) = (None, None);
                return self.mount_diff(cx);
            }
        };
        let file = self.file.take();
        let file = file.and_then(|f| ready.files.iter().find(|x| x.path == f.path).cloned());
        self.refs = Refs::Ready(ready);
        match file {
            Some(f) => self.pick(f, cx),
            None => {
                self.draft = None;
                self.mount_diff(cx);
            }
        }
    }

    pub(super) fn act(&mut self, a: MrAction, cx: &mut Context<Self>) -> Task<bool> {
        if self.read_only || self.busy {
            return Task::ready(false);
        }
        let Some(mr) = &self.mr else {
            return Task::ready(false);
        };
        let edit = ForgeEdit::Review {
            project: mr.target_project.clone(),
            number: self.number,
            action: a,
        };
        self.busy = true;
        cx.notify();
        let done = self.scope.edit_forge(cx, self.repo.clone(), edit);
        kernel::spawn_entity_or(
            cx,
            || false,
            async move |this, cx| {
                let r = done.await;
                let ok = r.is_ok();
                cx.update(|cx| {
                    action_notice(
                        &r,
                        "Merge request updated",
                        "Could not update merge request",
                        cx,
                    )
                });
                this.update(cx, |this, cx| {
                    (this.busy, this.failure) = (false, r.err().map(|e| e.to_string()));
                    cx.notify();
                })
                .ok();
                ok
            },
        )
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if tab == self.tab {
            return;
        }
        if self.tab == Tab::Overview {
            self.merge = MergeWidget::default();
        }
        let (repo, n) = (
            Some((self.scope.clone(), self.repo.clone())),
            Some(self.number),
        );
        self.tab = tab;
        self.pipelines = (tab == Tab::Pipelines)
            .then(|| cx.new(|cx| Pipelines::new(repo, n, self.read_only, window, cx)));
        self.mount_diff(cx);
        self.resolve(cx);
    }
}

impl Render for MrPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let body = match (&self.error, &self.mr, self.tab, &self.refs) {
            (Some(e), ..) => note("mr.error", e.clone(), t.error),
            (_, None, ..) => note("mr.loading", "Loading…", t.muted),
            (_, Some(m), Tab::Overview, _) => self.overview(m, cx).into_any_element(),
            (_, Some(_), Tab::Pipelines, _) => div()
                .size_full()
                .children(self.pipelines.clone())
                .into_any_element(),
            (.., Refs::Failed(e)) => note("mr.refs", e.clone(), t.error),
            (_, _, Tab::Commits, Refs::Ready(r)) => self.commits(r, cx).into_any_element(),
            (.., Refs::Ready(r)) => self.changes(r, cx).into_any_element(),
            _ => note("mr.refs", "Loading…", t.muted),
        };
        let moved = matches!(&self.refs, Refs::Ready(r) if r.moved) && self.tab != Tab::Overview;
        let moved = moved.then(|| {
            labelled("mr.moved", MOVED)
                .flex()
                .flex_none()
                .items_center()
                .gap(ui::space::MD)
                .px(ui::space::XL)
                .py(ui::space::SM)
                .border_b_1()
                .border_color(t.line)
                .bg(t.warning.opacity(0.12))
                .child(MOVED)
                .child(
                    ui::button("mr.moved_refresh", "Refresh", cx)
                        .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
                )
        });
        let failure = self.failure.clone().map(|f| {
            let tip = f.clone();
            div()
                .flex()
                .flex_none()
                .items_center()
                .justify_between()
                .gap(ui::space::MD)
                .px(ui::space::XL)
                .py(ui::space::SM)
                .border_b_1()
                .border_color(t.line)
                .bg(t.error.opacity(0.1))
                .text_color(t.error)
                .child(
                    labeled("mr.failure", f)
                        .min_w_0()
                        .truncate()
                        .tooltip(ui::tooltip::for_text(tip)),
                )
                .child(
                    ui::icon_button("mr.dismiss", Icon::Close.size(SMALL_ICON), cx)
                        .test_support()
                        .tooltip(ui::tooltip::for_text("Dismiss"))
                        .on_hint_click(cx.listener(|this, _, _, cx| {
                            this.failure = None;
                            cx.notify();
                        })),
                )
        });
        div()
            .flex()
            .flex_col()
            .size_full()
            .child(self.header(window, cx))
            .children(failure)
            .children(moved)
            .child(div().flex_1().min_h_0().overflow_hidden().child(body))
    }
}

fn muted(text: impl Into<SharedString>, cx: &App) -> Div {
    page::muted(text, cx).flex_none().text_size(text::small())
}

/// Views of `threads`, each kept from `old` when it shows the same thread, so an open reply
/// survives a reload.
fn views(
    mut old: Vec<Entity<Thread>>,
    threads: Vec<types::Thread>,
    zone: bool,
    links: &Links,
    cx: &mut Context<MrPage>,
) -> Vec<Entity<Thread>> {
    let page = cx.weak_entity();
    let mut view = |t: types::Thread| {
        let same = old
            .iter()
            .position(|v| v.read(cx).thread().map(|x| &x.id) == Some(&t.id));
        match same {
            Some(i) => {
                let v = old.swap_remove(i);
                v.update(cx, |v, cx| v.set(t, links, cx));
                v
            }
            None => cx.new(|cx| Thread::new(page.clone(), t, zone, links, cx)),
        }
    };
    threads.into_iter().map(&mut view).collect()
}
