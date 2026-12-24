use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::types::{
    Branches, JobAction, Pipeline, PipelineAction, PipelineStatus, Project, Stage,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    App, Context, Div, Entity, FocusHandle, InteractiveElement, IntoElement, ListState,
    ParentElement, Render, Role, StatefulInteractiveElement, Styled, Subscription, Window, div,
    prelude::FluentBuilder,
};
use kit::Tone;
use kit::basis::{column, scroll};
use kit::controls::button;
use kit::patterns::{banner, empty};
use kit::tokens::{space, width};

use super::{failed, framed};
use crate::repos::{self, RepoScope};
use kernel::calls::{ForgeEdit, PipelineHosts, Scope};
use kernel::forge;
use kernel::resource::{Interest, Resource};
use kernel::workspace::Workspace;

mod item;
mod keys;
mod rows;
mod run;
mod runs;
mod toolbar;

pub(super) use item::status_dot;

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

fn status_word(s: &PipelineStatus) -> &'static str {
    use PipelineStatus::*;
    match s {
        Success => "Passed",
        Failed => "Failed",
        Running => "Running",
        Pending => "Pending",
        Manual => "Manual",
        Canceled => "Canceled",
        Skipped => "Skipped",
    }
}

fn collect_branches(b: &Branches) -> Vec<String> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for name in b
        .local
        .iter()
        .map(|l| l.name.as_str())
        .chain(b.remote.iter().map(|r| r.name.as_str()))
    {
        if name != "HEAD" && seen.insert(name) {
            out.push(name.to_string());
        }
    }
    out
}

type JobMap = HashMap<(String, u64), (Project, PipelineStatus, Interest<Vec<Stage>>)>;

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
    feed_all: bool,
    lists: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    hosts: HashMap<String, Interest<PipelineHosts>>,
    branches: HashMap<String, Vec<String>>,
    branches_loading: HashSet<String>,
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
    /// The last action's error.
    note: Option<String>,
    busy: bool,
    run: Option<run::RunForm>,
    /// What a form closed without Cancel had, for its next opening.
    left: Option<run::RunForm>,
    first_shown: bool,
    run_seq: u64,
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
        let subscriptions = vec![
            Workspace::observe(cx, |this, cx| this.sync(cx)),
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
            feed_all: false,
            lists: HashMap::new(),
            hosts: HashMap::new(),
            branches: HashMap::new(),
            branches_loading: HashSet::new(),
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
            left: None,
            first_shown: false,
            run_seq: 0,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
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
        self.run = None;
        self.run_seq += 1;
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
        if (scope_changed || repos_changed || self.is_all())
            && matches!(self.branch_filter, BranchFilter::Branch(_))
        {
            self.branch_filter = BranchFilter::Current;
        }
        let want_all = self.mr.is_none() && !matches!(self.branch_filter, BranchFilter::Current);
        let all_changed = want_all != self.feed_all;

        if !scope_changed && !repos_changed && !all_changed {
            cx.notify();
            return;
        }

        if scope_changed {
            self.subjects.clear();
            self.branches.clear();
            self.branches_loading.clear();
            self.run = None;
            self.run_seq += 1;
        }
        if scope_changed || repos_changed {
            self.expanded.clear();
            self.jobs.clear();
            self.note = None;
            self.busy = false;
        } else if all_changed {
            self.expanded.clear();
            self.jobs.clear();
        }

        self.scope = scope;
        self.active_repos = active_repos;
        self.feed_all = want_all;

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
        let repos = self.active_repos.clone();
        for repo in &repos {
            let list = forge::pipelines(cx, self.scope.clone(), repo, self.mr, self.feed_all);
            let r = repo.clone();
            let sub = cx.observe(&list, move |this, list, cx| {
                this.landed(&r, list, cx);
            });
            let interest = Interest::shared_view(list.clone(), cx);
            self.lists.insert(repo.clone(), (interest, sub));
            self.landed(repo, list, cx);
        }

        if let Some(repo) = self.single_repo().map(String::from) {
            self.ensure_branches(&repo, false, cx);
        }
        cx.notify();
    }

    fn ensure_branches(&mut self, repo: &str, force: bool, cx: &mut Context<Self>) {
        if (!force && self.branches.contains_key(repo))
            || !self.branches_loading.insert(repo.to_string())
        {
            return;
        }
        let scope = self.scope.id().clone();
        let path = repo.to_string();
        let task = self.scope.branches(cx, path.clone());
        kernel::spawn_entity(cx, async move |this, cx| {
            let res = task.await;
            this.update(cx, |this, cx| {
                if this.scope.id() != &scope {
                    return;
                }
                this.branches_loading.remove(&path);
                if let Ok(branches) = res {
                    this.branches.insert(path, collect_branches(&branches));
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn landed(
        &mut self,
        repo: &str,
        list: Entity<Resource<Vec<Pipeline>>>,
        cx: &mut Context<Self>,
    ) {
        self.cache = None;
        let list = list.read(cx);
        if list.loading() || list.error.is_some() {
            return;
        }
        let Some(pipelines) = list.value.clone() else {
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
                if self.expanded.contains(&key) || forge::active(&p.status) || changed {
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
                let jobs = forge::jobs(cx, self.scope.clone(), &repo, &p.project, p.id);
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
        kernel::spawn_entity(cx, async move |this, cx| {
            if let Ok(found) = task.await {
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
        })
        .detach();
    }

    pub(super) fn refresh(&mut self, cx: &mut Context<Self>) {
        self.note = None;
        for (list, _) in self.lists.values() {
            list.refresh(cx);
        }
        if let Some(repo) = self.single_repo().map(String::from) {
            self.ensure_branches(&repo, true, cx);
        }
        if let Some(repo) = self.run.as_ref().map(|f| f.repo.clone()) {
            self.ensure_branches(&repo, true, cx);
        }
        cx.notify();
    }

    fn toggle(&mut self, repo: &str, p: &Pipeline, cx: &mut Context<Self>) {
        let key = (repo.to_string(), p.id);
        if !self.expanded.remove(&key) {
            self.expanded.insert(key.clone());
            self.jobs.entry(key).or_insert_with(|| {
                let jobs = forge::jobs(cx, self.scope.clone(), repo, &p.project, p.id);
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
        let scope = self.scope.id().clone();
        let start = matches!(edit, ForgeEdit::Run(_));
        let failure = match &edit {
            ForgeEdit::Run(_) => "Could not start pipeline",
            ForgeEdit::Pipeline { .. } => "Could not update pipeline",
            ForgeEdit::Job { .. } => "Could not update job",
            ForgeEdit::Review { .. } => unreachable!(),
        };
        let done = self.scope.edit_forge(cx, repo.clone(), edit);
        kernel::spawn_entity(cx, async move |this, cx| {
            let r = done.await;
            let error = r.as_ref().err().map(|e| e.to_string());
            let shown = this.update(cx, |this, cx| {
                if this.scope.id() != &scope {
                    return;
                }
                this.busy = false;
                match error {
                    None => {
                        if start {
                            this.run = None;
                        }
                        if let Some(pid) = refresh_pipeline
                            && let Some((_, _, jobs)) = this.jobs.get(&(repo.clone(), pid))
                        {
                            jobs.refresh(cx);
                        }
                    }
                    error => this.note = error,
                }
                cx.notify();
            });
            if let (Err(_), Err(e)) = (shown, r) {
                cx.update(|cx| failed(failure, &e, cx));
            }
        })
        .detach();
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

    fn setup_note_text(&self, repo: &str, cx: &App) -> String {
        self.hosts
            .get(repo)
            .and_then(|h| h.read(cx).value.as_ref()?.setup.clone())
            .unwrap_or_default()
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
        let (body, bar_note, setup_off) = if self.active_repos.is_empty() {
            let add = button("pipelines.addRepo", "Add a repository")
                .on_click(|_, window, cx| repos::open_add(window, cx));
            let state = empty("No repository").id("pipelines.note").button(add);
            (
                scroll("pipelines.empty", self.placed(state).pb(space::XL)).into_any_element(),
                None,
                true,
            )
        } else if self.is_all() {
            self.render_all(ringed, cx)
        } else {
            self.render_single(ringed, cx)
        };

        let show_controls = self.mr.is_none() && !self.active_repos.is_empty() && !setup_off;
        let stale = bar_note.filter(|_| self.run.is_none()).map(|e| {
            let retry = button("pipelines.retry", "Try again")
                .on_click(cx.listener(|this, _, _, cx| this.refresh(cx)));
            self.placed(banner("pipelines.note", e).tone(Tone::Bad).button(retry))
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
