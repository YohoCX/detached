use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::types::{JobAction, Pipeline, PipelineAction, PipelineStatus, Project, Stage};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, ListState,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription, Task, Window,
    div, prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{column, scroll};
use kit::controls::button;
use kit::patterns::{banner, empty};
use kit::tokens::{space, width};

use super::framed;
use crate::repos::{self, RepoScope};
use kernel::calls::{ForgeEdit, PipelineHosts, Scope, ScopeId};
use kernel::forge;
use kernel::resource::{Interest, Resource};
use kernel::workspace::{Event, Workspace};

mod item;
mod keys;
mod rows;
mod run;
mod runs;
mod toolbar;

const PREFETCH_JOBS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusFilter {
    All,
    Running,
    Failed,
}

impl StatusFilter {
    pub(super) fn matches(self, status: &PipelineStatus) -> bool {
        match self {
            Self::All => true,
            Self::Running => matches!(status, PipelineStatus::Running | PipelineStatus::Pending),
            Self::Failed => matches!(status, PipelineStatus::Failed),
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
enum BranchFilter {
    Current,
    All,
    Branch(String),
}

type JobMap = HashMap<(String, u64), (Project, PipelineStatus, Interest<Vec<Stage>>)>;

#[derive(Clone)]
pub(super) enum RetryAct {
    Edit {
        repo: String,
        edit: Box<ForgeEdit>,
        refresh_pipeline: Option<u64>,
    },
    OpenRun(String),
}

pub(super) struct ActNote {
    pub(super) error: String,
    pub(super) retry: Option<RetryAct>,
}

/// Pipelines for one repo or all session repos; with `mr`, that MR's pipelines alone.
pub struct Pipelines {
    read_only: bool,
    /// Fixed repo (e.g. an MR page's Pipelines tab); None uses `repo_scope`.
    fixed: Option<(Scope, String)>,
    mr: Option<u64>,
    scope: Scope,
    repo_scope: RepoScope,
    branch_filter: BranchFilter,
    status_filter: StatusFilter,
    active_repos: Vec<String>,
    feed: BranchFilter,
    lists: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    hosts: HashMap<String, Interest<PipelineHosts>>,
    subjects: HashMap<(String, String), Option<String>>,
    expanded: HashSet<(String, u64)>,
    jobs: JobMap,
    list: ListState,
    list_keys: Vec<rows::PipelineListKey>,
    cache: Option<Rc<Vec<rows::CachedPipeline>>>,
    focus: FocusHandle,
    /// Where the keyboard is in the list.
    at: Option<keys::At>,
    /// The next frame scrolls there.
    reveal: bool,
    /// The last action's error and how to repeat it.
    note: Option<ActNote>,
    busy: bool,
    run: Option<run::RunForm>,
    /// What forms closed without Cancel had, for their next opening; in memory only, a value may
    /// be a secret.
    left: HashMap<(ScopeId, String), run::RunForm>,
    first_shown: bool,
    /// Counts the acts and the repositories left, so an answer knows whether it still belongs here.
    act_seq: u64,
    /// Reads what a run needs, for the form.
    asking: Option<Task<()>>,
    seen: bool,
    _subscriptions: Vec<Subscription>,
}

impl Pipelines {
    pub fn new(
        repo: Option<(Scope, String)>,
        mr: Option<u64>,
        read_only: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let workspace = Workspace::global(cx);
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
            cx.subscribe(&workspace, |this, _, e: &Event, cx| {
                if let Event::Status(repo) = e {
                    this.retry_subjects(Some(repo), true, cx);
                    if this.active_repos.contains(repo) {
                        cx.notify();
                    }
                }
            }),
            cx.on_focus(&focus, window, |_, _, cx| cx.notify()),
            cx.on_blur(&focus, window, |_, _, cx| cx.notify()),
        ];
        let mut this = Pipelines {
            read_only,
            fixed: repo,
            mr,
            scope: Workspace::get(cx).scope().clone(),
            repo_scope: RepoScope::Follow,
            branch_filter: BranchFilter::Current,
            status_filter: StatusFilter::All,
            active_repos: vec![],
            feed: BranchFilter::Current,
            lists: HashMap::new(),
            hosts: HashMap::new(),
            subjects: HashMap::new(),
            expanded: HashSet::new(),
            jobs: HashMap::new(),
            list: runs::top_list(),
            list_keys: Vec::new(),
            cache: None,
            focus,
            at: None,
            reveal: false,
            note: None,
            busy: false,
            run: None,
            left: HashMap::new(),
            first_shown: false,
            act_seq: 0,
            asking: None,
            seen: true,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    pub(super) fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.sync(cx);
        }
        for hosts in self.hosts.values_mut() {
            hosts.hold(seen, cx);
        }
        for (list, _) in self.lists.values_mut() {
            list.hold(seen, cx);
        }
        for (_, _, jobs) in self.jobs.values_mut() {
            jobs.hold(seen, cx);
        }
        if seen {
            self.retry_subjects(None, false, cx);
            cx.notify();
        }
    }

    /// The single repo this view targets, or `None` when it shows several.
    pub fn picked_repo(&self, _: &App) -> Option<String> {
        self.single_repo().map(String::from)
    }

    fn is_all(&self) -> bool {
        self.active_repos.len() != 1
    }

    fn single_repo(&self) -> Option<&str> {
        (!self.is_all())
            .then(|| self.active_repos.first().map(String::as_str))
            .flatten()
    }

    pub(super) fn show_repo(&mut self, repo: String, cx: &mut Context<Self>) {
        self.set_repo_scope(RepoScope::Pinned(repo), cx);
    }

    fn set_repo_scope(&mut self, scope: RepoScope, cx: &mut Context<Self>) {
        if self.fixed.is_some() || self.repo_scope == scope {
            return;
        }
        self.repo_scope = scope;
        self.leave_run();
        self.asking = None;
        self.sync(cx);
    }

    fn set_branch_filter(&mut self, filter: BranchFilter, cx: &mut Context<Self>) {
        if self.mr.is_some() || self.branch_filter == filter {
            return;
        }
        self.branch_filter = filter;
        self.reset_list();
        self.sync(cx);
        self.prefetch_visible_jobs(cx);
        cx.notify();
    }

    fn set_status_filter(&mut self, status: StatusFilter, cx: &mut Context<Self>) {
        if self.status_filter == status {
            return;
        }
        self.status_filter = status;
        self.reset_list();
        self.prefetch_visible_jobs(cx);
        cx.notify();
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        if !self.seen {
            return;
        }
        let w = Workspace::get(cx);
        let (scope, active_repos) = match &self.fixed {
            Some((scope, repo)) => (scope.clone(), vec![repo.clone()]),
            None => (
                w.scope().clone(),
                self.repo_scope
                    .mission_repos(w)
                    .into_iter()
                    .map(String::from)
                    .collect(),
            ),
        };
        let scope_changed = scope.id() != self.scope.id();
        let repos_changed = active_repos != self.active_repos;
        if (scope_changed || repos_changed || active_repos.len() != 1)
            && matches!(self.branch_filter, BranchFilter::Branch(_))
        {
            self.branch_filter = BranchFilter::Current;
        }
        let want_feed = if self.mr.is_some() {
            BranchFilter::Current
        } else {
            self.branch_filter.clone()
        };
        let feed_changed = want_feed != self.feed;

        if !scope_changed && !repos_changed && !feed_changed {
            cx.notify();
            return;
        }

        if scope_changed {
            self.subjects.clear();
            self.leave_run();
            self.asking = None;
        }
        if scope_changed || repos_changed {
            self.expanded.clear();
            self.jobs.clear();
            self.note = None;
            self.busy = false;
            self.act_seq += 1;
        } else if feed_changed {
            self.expanded.clear();
            self.jobs.clear();
        }

        self.scope = scope;
        self.active_repos = active_repos;
        self.feed = want_feed;

        let active_set: HashSet<&str> = self.active_repos.iter().map(String::as_str).collect();
        if scope_changed {
            self.hosts.clear();
        } else {
            self.hosts.retain(|r, _| active_set.contains(r.as_str()));
        }
        for repo in &self.active_repos {
            self.hosts.entry(repo.clone()).or_insert_with(|| {
                Interest::shared_view(forge::pipeline_hosts(cx, self.scope.clone(), repo), cx)
            });
        }

        self.reset_list();
        self.lists.clear();
        let (all, branch) = match &self.feed {
            BranchFilter::Current => (false, None),
            BranchFilter::All => (true, None),
            BranchFilter::Branch(branch) => (false, Some(branch.clone())),
        };
        let repos = self.active_repos.clone();
        for repo in &repos {
            let list = forge::pipelines(cx, self.scope.clone(), repo, self.mr, all, branch.clone());
            let r = repo.clone();
            let sub = cx.observe(&list, move |this, list, cx| {
                this.landed(&r, list, cx);
            });
            let interest = Interest::shared_view(list.clone(), cx);
            self.lists.insert(repo.clone(), (interest, sub));
            self.landed(repo, list, cx);
        }

        cx.notify();
    }

    fn landed(
        &mut self,
        repo: &str,
        list: Entity<Resource<Vec<Pipeline>>>,
        cx: &mut Context<Self>,
    ) {
        self.cache = None;
        let (loading, error, pipelines) = {
            let list = list.read(cx);
            (list.loading(), list.error.clone(), list.value.clone())
        };
        if let Some(err) = error {
            super::note_login(self.scope.id(), &err, cx);
            return;
        }
        if loading {
            return;
        }
        let Some(pipelines) = pipelines else {
            return;
        };
        let ids: HashSet<u64> = pipelines.iter().map(|p| p.id).collect();
        self.expanded
            .retain(|(r, id)| r != repo || ids.contains(id));
        self.jobs.retain(|(r, id), (project, _, _)| {
            r != repo
                || pipelines
                    .iter()
                    .any(|p| p.id == *id && &p.project == project)
        });
        // The runs of one request are few: the newest shows its jobs at once.
        if self.mr.is_some()
            && !self.first_shown
            && let Some(newest) = pipelines.first()
        {
            self.first_shown = true;
            self.toggle(repo, newest, cx);
        }
        for p in &pipelines {
            let key = (repo.to_string(), p.id);
            if let Some((_, prev_status, jobs)) = self.jobs.get_mut(&key) {
                let changed = *prev_status != p.status;
                *prev_status = p.status.clone();
                let retry = self.expanded.contains(&key) && jobs.read(cx).error.is_some();
                if changed {
                    let active = forge::active(&p.status);
                    forge::jobs(cx, self.scope.clone(), repo, &p.project, p.id, active);
                }
                if changed || retry {
                    jobs.refresh(cx);
                }
            }
        }
        self.prefetch_visible_jobs(cx);
        self.load_subjects(repo, &pipelines, cx);
    }

    fn prefetch_visible_jobs(&mut self, cx: &mut Context<Self>) {
        if self.is_all() || self.mr.is_some() {
            return;
        }
        let Some(repo) = self.single_repo().map(String::from) else {
            return;
        };
        let Some(pipelines) = self
            .lists
            .get(&repo)
            .and_then(|(l, _)| l.read(cx).value.clone())
        else {
            return;
        };
        let visible: Vec<Pipeline> = pipelines
            .into_iter()
            .filter(|p| self.matches_filters(p))
            .take(PREFETCH_JOBS)
            .collect();
        for p in visible {
            let key = (repo.clone(), p.id);
            self.jobs.entry(key).or_insert_with(|| {
                let active = forge::active(&p.status);
                let jobs = forge::jobs(cx, self.scope.clone(), &repo, &p.project, p.id, active);
                (
                    p.project.clone(),
                    p.status.clone(),
                    Interest::view(jobs, cx),
                )
            });
        }
    }

    fn load_subjects(&mut self, repo: &str, pipelines: &[Pipeline], cx: &mut Context<Self>) {
        let mut missing = Vec::new();
        for p in pipelines {
            if p.sha.is_empty() {
                continue;
            }
            let key = (repo.to_string(), p.sha.clone());
            if let Entry::Vacant(e) = self.subjects.entry(key) {
                e.insert(None);
                missing.push(p.sha.clone());
            }
        }
        if missing.is_empty() {
            return;
        }
        let scope = self.scope.id().clone();
        let path = repo.to_string();
        let asked = missing.clone();
        let task = self.scope.commit_subjects(cx, path.clone(), missing);
        kernel::spawn_entity(cx, async move |this, cx| match task.await {
            Ok(found) => {
                this.update(cx, |this, cx| {
                    if this.scope.id() != &scope || found.is_empty() {
                        return;
                    }
                    for (full, subject) in found {
                        this.subjects
                            .insert((path.clone(), full.clone()), Some(subject.clone()));
                        for req in &asked {
                            if full.starts_with(req) {
                                this.subjects
                                    .insert((path.clone(), req.clone()), Some(subject.clone()));
                            }
                        }
                    }
                    cx.notify();
                })
                .ok();
            }
            Err(_) => {
                this.update(cx, |this, _| {
                    if this.scope.id() != &scope {
                        return;
                    }
                    for req in &asked {
                        if matches!(this.subjects.get(&(path.clone(), req.clone())), Some(None)) {
                            this.subjects.remove(&(path.clone(), req.clone()));
                        }
                    }
                })
                .ok();
            }
        })
        .detach();
    }

    fn retry_subjects(&mut self, repo: Option<&str>, drop_missing: bool, cx: &mut Context<Self>) {
        if drop_missing {
            self.subjects
                .retain(|(r, _), s| s.is_some() || repo.is_some_and(|only| r != only));
        }
        if !self.seen {
            return;
        }
        let targets: Vec<(String, Vec<Pipeline>)> = self
            .lists
            .iter()
            .filter(|(r, _)| repo.is_none_or(|only| r.as_str() == only))
            .filter_map(|(r, (list, _))| Some((r.clone(), list.read(cx).value.clone()?)))
            .collect();
        for (r, pipelines) in targets {
            self.load_subjects(&r, &pipelines, cx);
        }
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        for hosts in self.hosts.values() {
            hosts.refresh(cx);
        }
        for (list, _) in self.lists.values() {
            list.refresh(cx);
        }
        for key in &self.expanded {
            if let Some((_, _, jobs)) = self.jobs.get(key) {
                jobs.refresh(cx);
            }
        }
        self.retry_subjects(None, true, cx);
        cx.notify();
    }

    fn toggle(&mut self, repo: &str, p: &Pipeline, cx: &mut Context<Self>) {
        let key = (repo.to_string(), p.id);
        self.at = Some(keys::At {
            repo: repo.into(),
            run: p.id,
            job: None,
        });
        if !self.expanded.remove(&key) {
            self.expanded.insert(key.clone());
            self.jobs.entry(key).or_insert_with(|| {
                let active = forge::active(&p.status);
                let jobs = forge::jobs(cx, self.scope.clone(), repo, &p.project, p.id, active);
                (
                    p.project.clone(),
                    p.status.clone(),
                    Interest::view(jobs, cx),
                )
            });
        }
        cx.notify();
    }

    fn act(
        &mut self,
        repo: String,
        edit: ForgeEdit,
        refresh_pipeline: Option<u64>,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.busy {
            return;
        }
        (self.busy, self.note) = (true, None);
        cx.notify();
        self.act_seq += 1;
        let (scope, seq) = (self.scope.id().clone(), self.act_seq);
        let start = matches!(edit, ForgeEdit::Run(_));
        let failure = match &edit {
            ForgeEdit::Run(_) => "Could not start pipeline",
            ForgeEdit::Pipeline { .. } => "Could not update pipeline",
            ForgeEdit::Job { .. } => "Could not update job",
            ForgeEdit::Review { .. } => unreachable!(),
        };
        let retry = RetryAct::Edit {
            repo: repo.clone(),
            edit: Box::new(edit.clone()),
            refresh_pipeline,
        };
        let done = self.scope.edit_forge(cx, repo.clone(), edit);
        kernel::spawn_entity(cx, async move |this, cx| {
            let Err(e) = done.await else {
                _ = this.update(cx, |this, cx| {
                    if start {
                        // The form may have been left meanwhile.
                        this.left.remove(&(scope, repo.clone()));
                    }
                    if this.act_seq != seq {
                        return;
                    }
                    this.busy = false;
                    if start {
                        this.run.take_if(|run| run.repo == repo);
                    }
                    if let Some(pid) = refresh_pipeline
                        && let Some((_, _, jobs)) = this.jobs.get(&(repo, pid))
                    {
                        jobs.refresh(cx);
                    }
                    cx.notify();
                });
                return;
            };
            crate::tell(&this, cx, format!("{failure}: {e}"), |this, _, cx| {
                let here = this.act_seq == seq;
                if here {
                    let error = e.to_string();
                    super::note_login(this.scope.id(), &error, cx);
                    let note = ActNote {
                        error,
                        retry: Some(retry.clone()),
                    };
                    (this.busy, this.note) = (false, Some(note));
                    cx.notify();
                }
                here
            });
        })
        .detach();
    }

    fn retry_act(&mut self, act: RetryAct, window: &mut Window, cx: &mut Context<Self>) {
        match act {
            RetryAct::Edit {
                repo,
                edit,
                refresh_pipeline,
            } => self.act(repo, *edit, refresh_pipeline, cx),
            RetryAct::OpenRun(repo) => self.open_run_for(Some(repo), window, cx),
        }
    }

    /// The runs of a request stand under its tabs, any others in the frame of their page.
    fn placed(&self, inner: impl IntoElement) -> Div {
        match self.mr {
            Some(_) => div().w_full().max_w(width::page()).child(inner),
            None => framed(inner),
        }
    }

    fn has_setup_problem(&self, repo: &str, cx: &App) -> bool {
        self.hosts
            .get(repo)
            .and_then(|h| h.read(cx).value.as_ref())
            .is_some_and(|h| h.setup.is_some())
    }

    fn pipeline_action(
        &mut self,
        repo: String,
        project: Project,
        id: u64,
        a: PipelineAction,
        cx: &mut Context<Self>,
    ) {
        self.act(
            repo,
            ForgeEdit::Pipeline {
                project,
                id,
                action: a,
            },
            Some(id),
            cx,
        );
    }

    fn job_action(
        &mut self,
        repo: String,
        pipeline_id: u64,
        project: Project,
        id: u64,
        a: JobAction,
        cx: &mut Context<Self>,
    ) {
        self.act(
            repo,
            ForgeEdit::Job {
                project,
                id,
                action: a,
            },
            Some(pipeline_id),
            cx,
        );
    }
}

impl Render for Pipelines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ringed = self.focus.contains_focused(window, cx) && window.last_input_was_keyboard();
        let (body, read_error, setup_off) = if self.active_repos.is_empty() {
            let add = button("pipelines.addRepo", "Add a repository")
                .on_click(|_, window, cx| repos::open_add(window, cx));
            let state = empty("No repository").id("pipelines.note").button(add);
            (
                scroll("pipelines.empty", self.placed(state).pb(space::XL)).into_any_element(),
                None,
                true,
            )
        } else {
            self.render_repos(ringed, cx)
        };

        let show_controls = self.mr.is_none() && !self.active_repos.is_empty() && !setup_off;
        let note = match (&self.note, read_error) {
            _ if self.run.is_some() => None,
            (Some(act), _) => Some((act.error.clone(), act.retry.clone())),
            (None, Some(err)) => Some((err, None)),
            (None, None) => None,
        };
        let stale = note.map(|(e, act)| {
            let retry = button("pipelines.retry", "Try again").on_click(cx.listener(
                move |this, _, window, cx| match act.clone() {
                    Some(act) => this.retry_act(act, window, cx),
                    None => this.refresh(cx),
                },
            ));
            let act = super::error_action("pipelines.accounts", &e, retry);
            self.placed(banner("pipelines.note", e).tone(Tone::Bad).button(act))
                .flex_none()
                .pb(space::MD)
        });

        column()
            .id("pipelines.app")
            .test_support()
            .role(Role::Main)
            .aria_label("Pipelines")
            .size_full()
            .min_h_0()
            .gap_0()
            .overflow_hidden()
            .when(self.mr.is_none(), |d| {
                let head = framed(self.head(setup_off, cx)).flex_none();
                d.child(head.pt(space::XL).pb(space::LG))
            })
            .when(show_controls, |d| {
                d.child(framed(self.controls(cx)).flex_none().pb(space::MD))
            })
            .children(stale)
            .child(self.walked(cx).child(body))
            .children(self.run.as_ref().map(|f| {
                // Marks the floating sheet boundary for modal reachability checks.
                div().id("modal.panel").child(self.run_sheet(f, cx))
            }))
    }
}
