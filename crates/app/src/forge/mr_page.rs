//! One merge request: its head and its tabs.

mod changes;
mod commits;
mod head;
mod overview;
mod review;

use std::cell::RefCell;
use std::mem;
use std::rc::Rc;

use detached_core::error::Result;
use detached_core::types::{self, FileChange, Hunk, MergeRequest, MrAction, MrState};
use gpui_kit::base::{ElementExt, TestSupportExt};
use gpui_kit::{
    AnyElement, App, AppContext, Context, Entity, FocusHandle, InteractiveElement, IntoElement,
    ParentElement, Pixels, Render, ScrollHandle, SharedString, Size, StatefulInteractiveElement,
    Styled, Subscription, Task, Window, div, relative,
};
use kernel::activity::{Activity, Level};
use kernel::calls::{ForgeEdit, MrComparison, MrDetail, Scope, ScopeId};
use kernel::forge;
use kernel::resource::Interest;
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workspace::Workspace;
use kit::Tone;
use kit::basis::{Icon, column, list_keys, scroll};
use kit::controls::{AreaState, FieldEvent, FieldState, button, fill};
use kit::diff::Line;
use kit::frame::split;
use kit::markdown::Markdown;
use kit::patterns::{ListRow, banner, empty};
use kit::tokens::{space, width};

use super::Pipelines;
use super::merge::MergeWidget;
use super::mr::{bare_title, links, number};
use super::thread::{Drafts, Thread};
use crate::files::{DiffView, Links, markdown_options};
use crate::history::CommitDetails;
use crate::sizes;
use crate::util::first_line;
use review::{PendingReview, SUMMARY};

/// How wide the list of files or commits was left.
const LIST: &str = "size.mr.list";
const UNDER: &str = "size.mr.under";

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
    description: Option<Entity<Markdown>>,
    threads: Vec<Entity<Thread>>,
    comment: Entity<Thread>,
    review: Entity<AreaState>,
    pending_review: Option<PendingReview>,
    review_key: String,
    pub(super) merge: MergeWidget,
    pipelines: Option<Entity<Pipelines>>,
    refs: Refs,
    /// They are asked for again once the request was read again.
    stale: bool,
    commit: Option<(String, Entity<CommitDetails>)>,
    file: Option<FileChange>,
    /// On GitHub the PR diff's hunks of the file, which take line comments.
    hunks: Rc<RefCell<Vec<Hunk>>>,
    /// Only while Changes shows, since it takes F7 and Go to Line from the viewer.
    diff: Option<Entity<DiffView>>,
    /// The file's threads under their lines.
    zones: Vec<Entity<Thread>>,
    draft: Option<(Line, Entity<Thread>)>,
    drafts: Drafts,
    jira: crate::jira::JiraKeyCache,
    /// Narrows the list of files.
    find: Entity<FieldState>,
    /// Of the list of commits or files, whose arrows pick the next one.
    list: FocusHandle,
    list_scroll: ScrollHandle,
    /// Of the page: a narrow one has the list over what is picked.
    size: Size<Pixels>,
    seen: bool,
    _hunks: Task<()>,
    _typed: [Subscription; 2],
}

/// Picks a row by its place.
type Go = fn(&mut MrPage, usize, &mut Context<MrPage>);

/// The remote chosen for the requests of `repo`.
fn remote_of<'a>(scope: &ScopeId, repo: &str, cx: &'a App) -> Option<&'a String> {
    let settings = Settings::in_scope(cx, scope)?;
    crate::settings::kept_for(&settings.mr_remotes, (scope, repo), cx).next()
}

impl MrPage {
    pub(super) fn matches_remote(&self, cx: &App) -> bool {
        let remote = remote_of(self.scope.id(), &self.repo, cx);
        remote == self.remote.as_ref()
    }

    /// None until the MR loads.
    pub fn title(&self) -> Option<String> {
        let named = |mr| format!("{} {}", number(mr), first_line(bare_title(mr)));
        self.mr.as_ref().map(named)
    }

    pub fn raise(&self, cx: &App) {
        if let Some(d) = &self.diff {
            d.read(cx).raise(cx);
        }
    }

    pub(super) fn shown(&mut self, cx: &mut Context<Self>) {
        let detail = self.detail.read(cx);
        if detail.at.is_some() && !detail.loading() {
            self.detail.refresh(cx);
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
        let scope = Workspace::get(cx).scope().clone();
        let drafts = Drafts::of(scope.id(), &repo, number);
        let comment = cx.new(|cx| Thread::comment(page, drafts.clone(), window, cx));
        let review_key = scope
            .id()
            .ui_key("forge.review", &[&repo, &number.to_string()]);
        let pending_review: Option<PendingReview> = if read_only {
            None
        } else {
            ui_state::get(&review_key, cx)
        };
        let summary = drafts.get(SUMMARY, cx);
        let summary = summary.or_else(|| Some(pending_review.as_ref()?.summary.clone()));
        let review = cx.new(|cx| {
            let mut text = AreaState::new(window, cx)
                .auto_grow(2, 8)
                .placeholder("Review summary");
            if let Some(summary) = summary {
                fill(&mut text, summary, window, cx);
            }
            text
        });
        let typed = cx.subscribe(&review, |this, review, e: &FieldEvent, cx| {
            if matches!(e, FieldEvent::Change) {
                let words = review.read(cx).value();
                this.drafts.put(SUMMARY, &words, cx);
            }
            cx.notify();
        });
        let find = cx.new(|cx| FieldState::new(window, cx).placeholder(crate::files::FIND));
        let found = cx.subscribe_in(&find, window, |this, _, e: &FieldEvent, window, cx| {
            if matches!(e, FieldEvent::PressEnter { .. }) {
                this.pick_found(window, cx);
            } else {
                cx.notify();
            }
        });
        let remote = remote_of(scope.id(), &repo, cx).cloned();
        let detail = forge::mr(cx, scope.clone(), &repo, number);
        if let Some(err) = detail.read(cx).error.clone() {
            super::note_login(scope.id(), &err, cx);
        }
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
                } else if let Some(err) =
                    error.filter(|_| this.mr.is_none() || this.scope.is_connected())
                {
                    super::note_login(this.scope.id(), &err, cx);
                    this.error = Some(err);
                    if this.mr.is_none() {
                        this.merge = MergeWidget::default();
                    }
                    this.resolve(cx);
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
            description: None,
            threads: vec![],
            comment,
            review,
            pending_review,
            review_key,
            merge: MergeWidget::default(),
            pipelines: None,
            refs: Refs::Unresolved,
            stale: false,
            commit: None,
            file: None,
            hunks: Rc::default(),
            diff: None,
            zones: vec![],
            draft: None,
            drafts,
            jira: crate::jira::JiraKeyCache::default(),
            find,
            list: cx.focus_handle().tab_stop(true),
            list_scroll: ScrollHandle::new(),
            size: Size::default(),
            seen: true,
            _hunks: Task::ready(()),
            _typed: [typed, found],
        }
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.detail.hold(seen, cx);
        if let Some(runs) = &self.pipelines {
            runs.update(cx, |runs, cx| runs.set_seen(seen, cx));
        }
    }

    fn set(&mut self, m: MergeRequest, threads: Vec<types::Thread>, cx: &mut Context<Self>) {
        let changed = self.mr.as_ref().is_none_or(|old| {
            (&old.base_sha, &old.start_sha, &old.head_sha)
                != (&m.base_sha, &m.start_sha, &m.head_sha)
        });
        if mem::take(&mut self.stale) || changed {
            self.refs = Refs::Unresolved;
        }
        let old = mem::take(&mut self.threads);
        self.threads = views(old, threads, false, &links(&m), &self.drafts, cx);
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
        self.stale = true;
        if !matches!(self.refs, Refs::Ready(_)) {
            self.refs = Refs::Unresolved;
        }
        if let Some(runs) = &self.pipelines {
            runs.update(cx, |runs, cx| runs.refresh(cx));
        }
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
        (self.commit).take_if(|(sha, _)| ready.commits.iter().all(|c| c.sha != *sha));
        self.refs = Refs::Ready(ready);
        match file {
            Some(f) => self.pick(f, cx),
            None => {
                self.draft = None;
                self.mount_diff(cx);
            }
        }
        self.pick_first(cx);
    }

    /// Shows the first commit or file until another is picked.
    fn pick_first(&mut self, cx: &mut Context<Self>) {
        let Refs::Ready(ready) = &self.refs else {
            return;
        };
        match self.tab {
            Tab::Commits if self.commit.is_none() => {
                if let Some(first) = ready.commits.first() {
                    self.select(first.sha.clone(), cx);
                }
            }
            Tab::Changes if self.file.is_none() => {
                if let Some(first) = ready.files.first().cloned() {
                    self.pick(first, cx);
                }
            }
            _ => {}
        }
    }

    pub(super) fn is_busy(&self) -> bool {
        self.busy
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
                _ = this.update(cx, |this, cx| {
                    (this.busy, this.failure) = (false, None);
                    cx.notify();
                });
                if let Err(e) = &r {
                    let why = format!("Could not update merge request: {e}");
                    crate::tell(&this, cx, why, |this, _, cx| {
                        this.failure = Some(e.to_string());
                        cx.notify();
                        crate::window::in_sight(cx.entity_id(), cx)
                    });
                }
                r.is_ok()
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
        self.list_scroll = ScrollHandle::new();
        self.mount_diff(cx);
        self.pick_first(cx);
        self.resolve(cx);
    }
}

impl MrPage {
    pub(super) fn focus_list(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.list, cx);
    }

    /// A list with what is picked in it: at its right when there is room, else under it.
    /// The arrows go from the row `at` to the next one.
    fn beside(
        &self,
        id: &'static str,
        (head, rows): (impl IntoElement, Vec<ListRow>),
        (at, go): (usize, Go),
        picked: impl IntoElement,
        cx: &Context<Self>,
    ) -> AnyElement {
        let (wide, count) = (self.size.width >= width::letters(90), rows.len());
        let step = cx.processor(move |this: &mut Self, to: usize, window, cx| {
            window.focus(&this.list, cx);
            this.list_scroll.scroll_to_item(to + 1);
            go(this, to, cx);
        });
        let list = scroll(id, head).children(rows).track(&self.list_scroll);
        let list = div().size_full().track_focus(&self.list).child(list);
        let list = list_keys(at, count, &self.list, step).on(list);
        if !wide {
            let size = sizes::size(UNDER, relative(0.65), cx);
            return split("mr.split", size, list, picked, sizes::keep(UNDER))
                .below()
                .into_any_element();
        }
        let size = sizes::size(LIST, width::letters(34), cx);
        split("mr.split", size, picked, list, sizes::keep(LIST))
            .first()
            .into_any_element()
    }

    fn body(&self, cx: &mut Context<Self>) -> AnyElement {
        match (&self.error, &self.mr, self.tab, &self.refs) {
            (Some(e), None, ..) => {
                let retry = button("mr.retry", "Try again")
                    .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
                let act = super::error_action("mr.accounts", e, retry);
                div()
                    .id("mr.error")
                    .test_support()
                    .aria_label(e.clone())
                    .size_full()
                    .child(empty(e.clone()).button(act))
                    .into_any_element()
            }
            (_, None, ..) => words("mr.loading", "Loading…"),
            (_, Some(m), Tab::Overview, _) => self.overview(m, cx).into_any_element(),
            (_, Some(_), Tab::Pipelines, _) => div()
                .size_full()
                .children(self.pipelines.clone())
                .into_any_element(),
            (.., Refs::Failed(e)) => words("mr.refs", e.clone()),
            (_, _, Tab::Commits, Refs::Ready(r)) => self.commits(r, cx),
            (.., Refs::Ready(r)) => self.changes(r, cx),
            _ => words("mr.refs", "Loading…"),
        }
    }
}

impl Render for MrPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let stale = self.mr.as_ref().and(self.error.clone()).map(|why| {
            let again = button("mr.again", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            let act = super::error_action("mr.stale.accounts", &why, again);
            banner("mr.stale", why).tone(Tone::Bad).button(act)
        });
        let moved = matches!(&self.refs, Refs::Ready(r) if r.moved) && self.tab != Tab::Overview;
        let moved = moved.then(|| {
            let again = button("mr.moved_refresh", "Refresh")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            banner("mr.moved", MOVED).tone(Tone::Waits).button(again)
        });
        let failure = self.failure.clone().map(|why| {
            let dismiss = button("mr.dismiss", "Dismiss")
                .icon(Icon::Close)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.failure = None;
                    cx.notify();
                }));
            let b = banner("mr.failure", why.clone()).tone(Tone::Bad);
            let b = if super::is_login(&why) {
                b.button(
                    button("mr.failure.accounts", "Open Accounts")
                        .on_click(|_, _, cx| crate::settings::open(cx, "accounts")),
                )
            } else {
                b
            };
            b.button(dismiss)
        });
        let sheet = self.mr.as_ref().filter(|_| !self.read_only);
        let sheet = sheet.and_then(|m| self.merge.sheet(m, self.busy, cx));
        let page = cx.entity();
        column()
            .size_full()
            .min_h_0()
            .min_w_0()
            .gap_0()
            .px(space::XS)
            .on_prepaint(move |bounds, _, cx| {
                if page.read(cx).size != bounds.size {
                    let page = page.clone();
                    cx.defer(move |cx| {
                        page.update(cx, |page, cx| {
                            page.size = bounds.size;
                            cx.notify();
                        });
                    });
                }
            })
            .child(self.header(window, cx))
            .children(stale)
            .children(failure)
            .children(moved)
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .overflow_hidden()
                    .child(self.body(cx)),
            )
            .children(sheet)
    }
}

/// What stands where there is nothing else to show.
fn words(id: &'static str, words: impl Into<SharedString>) -> AnyElement {
    let words = words.into();
    div()
        .id(id)
        .test_support()
        .aria_label(words.clone())
        .size_full()
        .child(empty(words))
        .into_any_element()
}

/// Views of `threads`, each kept from `old` when it shows the same thread, so an open reply
/// survives a reload.
fn views(
    mut old: Vec<Entity<Thread>>,
    threads: Vec<types::Thread>,
    zone: bool,
    links: &Links,
    drafts: &Drafts,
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
            None => cx.new(|cx| Thread::new(page.clone(), t, zone, links, drafts.clone(), cx)),
        }
    };
    threads.into_iter().map(&mut view).collect()
}
