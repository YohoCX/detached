//! The Log panel: the current repo's commits with their graph, streamed in batches, its filters, and
//! the rows' context menu.

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use detached_core::types::{LogQuery, LogRefs, LogRow};
use gpui_kit::{
    App, AppContext, Context, Entity, FocusHandle, Pixels, ScrollStrategy, Subscription, Task,
    UniformListScrollHandle, Window, point, px,
};

mod acts;
mod filters;
mod rows;
mod view;

use filters::{FIELDS, Filters, LogFilters, PATH};

use super::{CommitDetails, Pick, lanes, pick};
use crate::actions::{self, Registration};
use crate::files::{DiffDoc, DiffOptions, DiffView, Side};
use crate::repos::RepoScope;
use kernel::blocking::QueryId;
use kernel::calls::{CommitComparison, Scope, ScopeId};
use kernel::doc::Doc;
use kernel::repo::Repo;
use kernel::resource::{self, Interest, On, Policy, Resource};
use kernel::workspace::{Event, Workspace};
use kit::controls::{FieldEvent, FieldState, Spot};

const DEBOUNCE: Duration = Duration::from_millis(300);

/// Registers `vcs.fileHistory`, which works with the Log closed.
pub(super) fn register(cx: &mut App) -> Registration {
    actions::register(cx, "vcs.fileHistory", file_history)
}

/// The Log on the shown file's repo and path; refs, text and author stay.
fn file_history(window: &mut Window, cx: &mut App) {
    let (repo, path) = match Workspace::get(cx).shown() {
        Some(Doc::File(l)) => (
            l.repo.clone(),
            crate::files::history_path(&l.repo, &l.path, l.rev.is_none(), None, cx),
        ),
        Some(Doc::Diff(d)) => {
            let orig = (d.left == Side::Head)
                .then_some(d.orig_path.as_deref())
                .flatten();
            (
                d.repo.clone(),
                crate::files::history_path(&d.repo, &d.path, d.right == Side::Worktree, orig, cx),
            )
        }
        _ => {
            return kernel::activity::say("Open a file to show its history", false, cx);
        }
    };
    super::open_file_history(repo, path, window, cx);
}

/// What reloads the log when it changes: HEAD moving or a fetch bringing commits.
type Head = Option<(Option<String>, Option<String>, u32)>;

fn head(cx: &App, scope: &ScopeId, repo: &str) -> Head {
    Repo::get_in(cx, scope, repo)?
        .status()
        .map(|st| (st.head.clone(), st.branch.clone(), st.behind))
}

pub struct Log {
    scope: Scope,
    rows: Vec<LogRow>,
    /// The most lanes a row needs.
    lanes: usize,
    /// Whether the rows came with lanes: not under a text or author filter.
    graph: bool,
    /// The rows of a reload, until there are as many as on screen.
    came: Option<Vec<LogRow>>,
    loading: bool,
    truncated: bool,
    error: Option<String>,
    head: Head,
    seq: u64,
    query: Option<(QueryId, Task<()>)>,
    scroll: UniformListScrollHandle,
    /// Of the row whose menu the keyboard opens.
    spot: Spot,
    /// The list's width, which decides whether rows show the author.
    width: Pixels,
    /// The whole log's width: a narrow one stacks its parts.
    room: Pixels,
    filters: Filters,
    own: Option<Filters>,
    repo_scope: RepoScope,
    names: Vec<String>,
    inputs: [Entity<FieldState>; 3],
    /// A field's pending change, applied when its timer fires.
    timers: [Option<Task<()>>; 3],
    line: Interest<()>,
    /// The selected rows by SHA, so a reload keeps them.
    sel: HashSet<String>,
    jump: Option<String>,
    /// Where Shift ranges start: its row, and its SHA, which a reload may move.
    anchor: (usize, String),
    /// The moving end of the selection, where arrows step from.
    cursor: (usize, String),
    focus: FocusHandle,
    comparison: CommitComparison,
    /// The side panel's commits, newest first, its comparison and the view.
    details: Option<(Vec<String>, CommitComparison, Entity<CommitDetails>)>,
    /// On a repository's page a commit's file stands in the list's place, not in a panel beside it.
    in_page: bool,
    diff: Option<Entity<DiffView>>,
    jira: crate::jira::JiraKeyCache,
    seen: bool,
    resync: bool,
    reload: bool,
    _subscriptions: Vec<Subscription>,
}

/// Tells `Log` when a lost line is back or a ref of `repo` moved: rows that stream in are no resource.
fn line(scope: &Scope, repo: Option<&str>, cx: &mut Context<Log>) -> Interest<()> {
    let policy = Policy {
        fresh_for: None,
        poll: None,
    };
    let (key, on) = match repo {
        Some(repo) => {
            let path = Workspace::get(cx).path_key_in(scope.id(), repo).to_owned();
            (format!("log.line\0{path}"), vec![On::Refs(path)])
        }
        None => ("log.line".into(), vec![]),
    };
    let ready = |_: &Scope, _: &App| Task::ready(Ok(()));
    let line = resource::named_for_view(cx, scope.clone(), key, policy, on, ready);
    let back = |log: &mut Log, cx: &mut Context<Log>| {
        if log.line.loaded(cx).is_some_and(Resource::loading) {
            if log.seen {
                log.refresh(cx);
            } else {
                log.resync = true;
                log.reload = true;
            }
        }
    };
    Interest::observe_view(line, false, back, cx)
}

impl Log {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::for_repo(window, None, cx)
    }

    pub fn for_repo(window: &mut Window, repo: Option<String>, cx: &mut Context<Self>) -> Self {
        let workspace = Workspace::global(cx);
        let inputs =
            FIELDS.map(|(_, hint, _)| cx.new(|cx| FieldState::new(window, cx).placeholder(hint)));
        let mut subscriptions = vec![
            cx.observe_in(&workspace, window, |this, _, window, cx| {
                if !this.seen {
                    this.resync = true;
                    return;
                }
                this.sync(window, cx)
            }),
            cx.subscribe_in(&workspace, window, |this, _, e: &Event, window, cx| {
                if !this.seen {
                    if let Event::Status(repo) = e
                        && this.filters.repo.as_ref() == Some(repo)
                    {
                        this.resync = true;
                    }
                    return;
                }
                if let Event::Status(repo) = e
                    && this.filters.repo.as_ref() == Some(repo)
                    && (this.error.is_some() || head(cx, this.scope.id(), repo) != this.head)
                {
                    this.load(true, cx);
                }
                this.sync(window, cx);
            }),
        ];
        for (i, input) in inputs.iter().enumerate() {
            let typed = cx.subscribe_in(input, window, move |this, input, e, window, cx| {
                if !matches!(e, FieldEvent::Change) {
                    return;
                }
                let value = input.read(cx).value().to_string();
                this.timers[i] = Some(cx.spawn_in(window, async move |this, cx| {
                    cx.background_executor().timer(DEBOUNCE).await;
                    this.update_in(cx, |this, window, cx| {
                        this.edit_filters(cx).fields[i] = value;
                        this.sync(window, cx);
                    })
                    .ok();
                }));
            });
            subscriptions.push(typed);
        }
        let repo_scope = match &repo {
            Some(r) => RepoScope::Pinned(r.clone()),
            None => RepoScope::Follow,
        };
        let scope = workspace.read(cx).view(cx).scope().clone();
        let mut log = Log {
            line: line(&scope, repo.as_deref(), cx),
            scope,
            rows: vec![],
            lanes: 0,
            graph: true,
            came: None,
            loading: false,
            truncated: false,
            error: None,
            head: None,
            seq: 0,
            query: None,
            scroll: UniformListScrollHandle::new(),
            spot: Spot::default(),
            width: px(0.),
            room: px(0.),
            filters: Filters::default(),
            own: repo.map(|repo| Filters {
                repo: Some(repo),
                ..Filters::default()
            }),
            repo_scope,
            names: vec![],
            inputs,
            timers: Default::default(),
            sel: HashSet::new(),
            jump: None,
            anchor: Default::default(),
            cursor: Default::default(),
            focus: cx.focus_handle().tab_stop(true),
            comparison: CommitComparison::Range,
            details: None,
            in_page: false,
            diff: None,
            jira: crate::jira::JiraKeyCache::default(),
            seen: true,
            resync: false,
            reload: false,
            _subscriptions: subscriptions,
        };
        log.sync(window, cx);
        log
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen && self.resync {
            cx.notify();
        }
    }

    fn catch_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !std::mem::take(&mut self.resync) {
            return;
        }
        let reload = std::mem::take(&mut self.reload);
        let seq = self.seq;
        self.sync(window, cx);
        if self.seq == seq
            && let Some(repo) = self.filters.repo.clone()
            && (reload || self.error.is_some() || head(cx, self.scope.id(), &repo) != self.head)
        {
            self.load(true, cx);
        }
    }

    pub(super) fn in_page(mut self) -> Self {
        self.in_page = true;
        self
    }

    pub(super) fn picked_repo(&self) -> Option<String> {
        self.filters.repo.clone()
    }

    fn edit_filters<'a>(&'a mut self, cx: &'a mut App) -> &'a mut Filters {
        self.own.as_mut().unwrap_or_else(|| {
            cx.default_global::<LogFilters>()
                .0
                .entry(self.scope.id().clone())
                .or_default()
        })
    }

    /// Resets refs and path when the repo changes, brings the widgets to the filters and the
    /// repo's branches, and reloads when the filters changed.
    fn sync(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let active = Workspace::get(cx).scope();
        let switched = self.own.is_none() && self.scope.id() != active.id();
        if switched {
            self.scope = active.clone();
            self.timers = Default::default();
        }
        let repo = match &self.own {
            Some(own) => own.repo.clone(),
            None => self
                .repo_scope
                .resolve(Workspace::get(cx))
                .map(String::from),
        };
        let names = repo
            .as_ref()
            .and_then(|r| Repo::get_in(cx, self.scope.id(), r)?.branch_names.as_ref());
        let names = names.map_or(&[][..], Vec::as_slice);
        if names != self.names {
            // Another branch puts its name on a commit.
            let reload = !self.names.is_empty() && self.filters.repo == repo;
            self.names = names.to_vec();
            cx.notify();
            if reload {
                self.load(true, cx);
            }
        }
        let left = self.filters.repo != repo;
        if left {
            self.timers[PATH] = None;
        }
        let f = self.edit_filters(cx);
        if f.repo != repo {
            (f.repo, f.refs) = (repo, LogRefs::All);
            f.fields[PATH].clear();
        }
        let f = f.clone();
        if f == self.filters && !switched {
            return;
        }
        self.jump = None;
        self.diff = None;
        let fields = self.filters.fields.iter().zip(&f.fields);
        for (i, (input, (old, new))) in self.inputs.iter().zip(fields).enumerate() {
            if (old != new || left && i == PATH) && input.read(cx).value().as_ref() != new {
                input.update(cx, |i, cx| i.set_value(new.clone(), window, cx));
            }
        }
        if f.repo != self.filters.repo || switched {
            self.line = line(&self.scope, f.repo.as_deref(), cx);
            self.rows.clear();
            self.sel.clear();
            self.details = None;
            if let Some(repo) = f.repo.clone() {
                Repo::update_in(cx, self.scope.id(), &repo, |r, cx| r.load_branch_names(cx));
            }
        }
        self.filters = f;
        self.load(false, cx);
    }

    /// Starts a query in place of the running one. The rows on screen stay until its first batch,
    /// and when it is the `same` query until as many have come, so that the place in them is kept.
    fn load(&mut self, same: bool, cx: &mut Context<Self>) {
        self.query = None;
        self.seq += 1;
        let seq = self.seq;
        (self.loading, self.error, self.truncated) = (false, None, false);
        cx.notify();
        let f = &self.filters;
        let Some(repo) = f.repo.clone() else { return };
        let [text, author, path] = f.fields.each_ref().map(|v| {
            let v = v.trim();
            (!v.is_empty()).then(|| v.to_string())
        });
        let ranged = matches!(&f.refs, LogRefs::Lines { .. });
        let graph = !ranged && text.is_none() && author.is_none();
        let query = LogQuery {
            refs: f.refs.clone(),
            path: if ranged {
                Some(f.fields[PATH].clone())
            } else {
                path
            },
            text,
            author,
        };
        self.head = head(cx, self.scope.id(), &repo);
        let this = cx.weak_entity();
        self.came = Some(vec![]);
        let need = if same { self.rows.len() } else { 0 };
        let (id, done) = self.scope.log(cx, repo, query, move |rows, cx| {
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                if let Some(mut came) = this.came.take() {
                    came.extend(rows);
                    if came.len() < need {
                        this.came = Some(came);
                        return;
                    }
                    this.renew(came, graph);
                } else {
                    this.lanes = rows.iter().map(lanes).fold(this.lanes, usize::max);
                    this.rows.extend(rows);
                }
                this.reveal_commit();
                cx.notify();
            })
            .ok();
        });
        let task = cx.spawn(async move |this, cx| {
            let done = done.await;
            this.update(cx, |this, cx| {
                if this.seq != seq {
                    return;
                }
                if let Some(came) = this.came.take() {
                    this.renew(came, graph);
                    this.reveal_commit();
                }
                this.loading = false;
                match done {
                    Ok(truncated) => this.truncated = truncated,
                    Err(error) => this.error = Some(error.to_string()),
                }
                this.keep_picked(same);
                this.show(cx);
                cx.notify();
            })
            .ok();
        });
        self.loading = true;
        self.query = Some((id, task));
    }

    /// Lets go of the picked commits that are gone. When all are and the query is the `same`, as
    /// after an amend, the one in their place is picked.
    fn keep_picked(&mut self, same: bool) {
        if self.sel.is_empty() || self.jump.is_some() {
            return;
        }
        let there = |sha: &String| self.rows.iter().any(|r| r.sha == *sha);
        self.sel.retain(there);
        if !self.sel.is_empty() || !same {
            return;
        }
        if let Some(last) = self.rows.len().checked_sub(1) {
            let i = self.anchor.0.min(last);
            self.sel = HashSet::from([self.rows[i].sha.clone()]);
            self.set_anchor(i);
        }
    }

    /// Puts `rows` in the place of those on screen, of which the top one stays where it is.
    fn renew(&mut self, rows: Vec<LogRow>, graph: bool) {
        let old = std::mem::replace(&mut self.rows, rows);
        self.lanes = self.rows.iter().map(lanes).max().unwrap_or(0);
        self.graph = graph;
        let list = self.scroll.0.borrow();
        let at = list.base_handle.offset();
        let Some(size) = list.last_item_size.filter(|_| at.y < px(0.)) else {
            return;
        };
        let height = size.contents.height / old.len().max(1) as f32;
        let top = (-at.y / height) as usize;
        if let Some(now) = old.get(top).and_then(|row| self.index(&row.sha)) {
            let y = at.y + height * (top as f32 - now as f32);
            list.base_handle.set_offset(point(at.x, y));
        }
    }

    fn clear_filters(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        filters.refs = LogRefs::All;
        filters.fields = Default::default();
        self.sync(window, cx);
        self.focus.focus(window, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        if let Some(repo) = self.filters.repo.clone() {
            Repo::update_in(cx, self.scope.id(), &repo, |r, cx| r.load_branch_names(cx));
        }
        self.load(true, cx);
    }

    fn index(&self, sha: &str) -> Option<usize> {
        self.rows.iter().position(|r| r.sha == sha)
    }

    fn set_anchor(&mut self, i: usize) {
        self.anchor = (i, self.rows[i].sha.clone());
        self.cursor = self.anchor.clone();
    }

    fn anchor(&self) -> usize {
        self.index(&self.anchor.1).unwrap_or(self.anchor.0)
    }

    pub(super) fn select_path(
        &mut self,
        path: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        if matches!(filters.refs, LogRefs::Lines { .. }) {
            filters.refs = LogRefs::All;
        }
        filters.fields[PATH] = path;
        self.sync(window, cx);
    }

    pub(super) fn select_lines(
        &mut self,
        path: String,
        refs: LogRefs,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.timers = Default::default();
        let filters = self.edit_filters(cx);
        filters.refs = refs;
        filters.fields[PATH] = path;
        self.sync(window, cx);
    }

    pub(super) fn select_commit(&mut self, sha: &str, cx: &mut Context<Self>) {
        self.sel = HashSet::from([sha.into()]);
        self.jump = Some(sha.into());
        self.comparison = CommitComparison::Range;
        self.reveal_commit();
        self.show(cx);
        cx.notify();
    }

    fn reveal_commit(&mut self) {
        if let Some(i) = self.jump.as_deref().and_then(|sha| self.index(sha)) {
            self.jump = None;
            self.set_anchor(i);
            self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
        }
    }

    fn choose(&mut self, i: usize, how: Pick, worktree: bool, cx: &mut Context<Self>) {
        self.jump = None;
        self.sel = pick(&self.rows, &self.sel, self.anchor(), i, how);
        if how != Pick::Range {
            self.set_anchor(i);
        } else {
            self.cursor = (i, self.rows[i].sha.clone());
        }
        self.comparison = if worktree {
            CommitComparison::Worktree
        } else {
            CommitComparison::Range
        };
        self.show(cx);
        // The details take room from the list.
        self.scroll.scroll_to_item(i, ScrollStrategy::Nearest);
    }

    /// Up or down from the cursor, or row 0 when nothing is selected.
    fn step(&mut self, down: bool, extends: bool, cx: &mut Context<Self>) {
        let Some(last) = self.rows.len().checked_sub(1) else {
            return;
        };
        let at = self.index(&self.cursor.1).unwrap_or(self.cursor.0);
        let i = match (self.sel.is_empty(), down) {
            (true, _) => 0,
            (false, true) => at + 1,
            (false, false) => at.saturating_sub(1),
        }
        .min(last);
        let how = match extends && !self.sel.is_empty() {
            true => Pick::Range,
            false => Pick::One,
        };
        self.choose(i, how, false, cx);
    }

    fn clear_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sel.clear();
        self.jump = None;
        self.details = None;
        self.diff = None;
        self.comparison = CommitComparison::Range;
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn show_diff(
        &mut self,
        doc: DiffDoc,
        focus: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(diff) = &self.diff {
            diff.update(cx, |diff, cx| diff.show(doc, cx));
        } else {
            let log = cx.weak_entity();
            let options = DiffOptions {
                on_close: Some(Rc::new(move |window, cx| {
                    log.update(cx, |this, cx| this.close_diff(window, cx)).ok();
                })),
                ..DiffOptions::default()
            };
            self.diff = Some(cx.new(|cx| DiffView::in_scope(self.scope.clone(), doc, options, cx)));
        }
        if let Some(diff) = self.diff.clone().filter(|_| focus) {
            diff.update(cx, |diff, cx| diff.focus_body(window, cx));
        }
        cx.notify();
    }

    fn close_diff(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.diff = None;
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// Puts the selected rows in the side panel in list order. A reload calls it once done, so
    /// the panel keeps its commits while the rows stream in.
    fn show(&mut self, cx: &mut Context<Self>) {
        let mut shas: Vec<String> = self
            .rows
            .iter()
            .filter(|r| self.sel.contains(&r.sha))
            .map(|r| r.sha.clone())
            .collect();
        if shas.is_empty() {
            shas.extend(self.jump.iter().cloned());
        }
        if shas.len() != 2 && self.comparison == CommitComparison::Between {
            self.comparison = CommitComparison::Range;
        }
        let comparison = self.comparison;
        let same = |d: &(Vec<String>, CommitComparison, _)| d.0 == shas && d.1 == comparison;
        if self.details.as_ref().map_or(shas.is_empty(), same) {
            return;
        }
        let repo = self.filters.repo.clone().unwrap_or_default();
        self.diff = None;
        let (log, opener) = (cx.weak_entity(), cx.weak_entity());
        let in_page = self.in_page;
        self.details = (!shas.is_empty()).then(|| {
            let view = cx.new(|cx| {
                let details = CommitDetails::comparison(
                    self.scope.clone(),
                    repo,
                    shas.clone(),
                    comparison,
                    cx,
                )
                .with_close(move |window, cx| {
                    log.update(cx, |this, cx| this.clear_selection(window, cx))
                        .ok();
                });
                match in_page {
                    true => details.with_open(move |doc, focus, window, cx| {
                        opener
                            .update(cx, |this, cx| this.show_diff(doc, focus, window, cx))
                            .ok();
                    }),
                    false => details,
                }
            });
            (shas, comparison, view)
        });
        cx.notify();
    }
}
