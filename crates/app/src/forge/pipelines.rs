use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::Instant;

use detached_core::types::{
    Branches, Job, JobAction, Pipeline, PipelineAction, PipelineStatus, Project, RepoInfo,
    RunPipeline, Stage, Workflow,
};
use gpui_kit::base::{TestSupportExt, TestTextExt};
use gpui_kit::component::Sizable;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::{
    AnyElement, App, AppContext, ClickEvent, Context, ElementId, Entity, FontWeight,
    InteractiveElement, IntoElement, ListState, MouseDownEvent, ParentElement, Pixels, Point,
    Render, Role, ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, deferred, div, list, prelude::FluentBuilder, relative,
};

use super::{action_notice, color, glyph, name, note, now, setup_note, took, tooltip};
use crate::settings;
use crate::util;
use kernel::calls::{ForgeEdit, ForgeRead, ForgeView, PipelineHosts, PipelineRunOptions, Scope};
use kernel::doc::{DocRef, Location};
use kernel::forge;
use kernel::nav;
use kernel::repo::Repo;
use kernel::resource::{Interest, Resource};
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, DrawnMenu, Edge, Icon, Menu, RepoScope, radius, text, theme};

const PREFETCH_JOBS: usize = 3;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StatusFilter {
    All,
    Running,
    Failed,
}

impl StatusFilter {
    fn matches(self, status: &PipelineStatus) -> bool {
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

struct RunForm {
    repo: String,
    project: Project,
    github: bool,
    branch: Entity<InputState>,
    branch_text: String,
    branch_open: bool,
    branch_filtering: bool,
    branch_hi: Option<usize>,
    branch_dismissed_at: Option<Point<Pixels>>,
    branch_scroll: ScrollHandle,
    workflows: Vec<Workflow>,
    workflow: usize,
    vars: Vec<RunVariable>,
    _branch: Subscription,
}

struct RunVariable {
    key: Entity<InputState>,
    value: Entity<InputState>,
    _changes: [Subscription; 2],
}

impl RunVariable {
    fn missing_key(&self, cx: &App) -> bool {
        self.key.read(cx).value().trim().is_empty() && !self.value.read(cx).value().is_empty()
    }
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

fn clock(secs: u64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

fn status_label(p: &Pipeline) -> String {
    if p.status == PipelineStatus::Running
        && let Some(started) = p.started
    {
        return format!("Running {}", clock((now() - started).max(0) as u64));
    }
    status_word(&p.status).into()
}

fn var_keys_key(project: &Project) -> String {
    format!("pipelines.varKeys.{}:{}", project.host, project.path)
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

struct CachedPipeline {
    repo: String,
    chip: Option<String>,
    row_id: ElementId,
    jobs_id: ElementId,
    pipeline: Pipeline,
}

type PipelineListKey = (String, u64, bool, Option<Instant>, bool);

/// Pipelines for one repo or all session repos; with `mr`, that MR's pipelines alone.
pub struct Pipelines {
    read_only: bool,
    embedded: bool,
    /// Fixed repo (e.g. an MR page's Pipelines tab); None uses `repo_scope`.
    fixed: Option<(Scope, String)>,
    mr: Option<u64>,
    scope: Scope,
    repo_scope: RepoScope,
    branch_filter: BranchFilter,
    status_filter: StatusFilter,
    session_repos: Vec<String>,
    active_repos: Vec<String>,
    feed_all: bool,
    lists: HashMap<String, (Interest<Vec<Pipeline>>, Subscription)>,
    project_lists: HashMap<String, Interest<Vec<Pipeline>>>,
    hosts: HashMap<String, Interest<PipelineHosts>>,
    branches: HashMap<String, Vec<String>>,
    branches_loading: HashSet<String>,
    subjects: HashMap<(String, String), Option<String>>,
    expanded: HashSet<(String, u64)>,
    jobs: JobMap,
    list: ListState,
    list_keys: Vec<PipelineListKey>,
    cache: Option<Rc<Vec<CachedPipeline>>>,
    /// The last action's error.
    note: Option<String>,
    busy: bool,
    run: Option<RunForm>,
    run_seq: u64,
    projects_open: bool,
    show_empty_projects: bool,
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
        Self::build(repo, mr, read_only, false, window, cx)
    }

    pub fn embedded(window: &mut Window, cx: &mut Context<Self>) -> Self {
        Self::build(None, None, false, true, window, cx)
    }

    fn build(
        repo: Option<(Scope, String)>,
        mr: Option<u64>,
        read_only: bool,
        embedded: bool,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscriptions = vec![Workspace::observe(cx, |this, cx| this.sync(cx))];
        let mut this = Pipelines {
            read_only,
            embedded,
            fixed: repo,
            mr,
            scope: Workspace::get(cx).scope().clone(),
            repo_scope: RepoScope::Follow,
            branch_filter: BranchFilter::Current,
            status_filter: StatusFilter::All,
            session_repos: vec![],
            active_repos: vec![],
            feed_all: false,
            lists: HashMap::new(),
            project_lists: HashMap::new(),
            hosts: HashMap::new(),
            branches: HashMap::new(),
            branches_loading: HashSet::new(),
            subjects: HashMap::new(),
            expanded: HashSet::new(),
            jobs: HashMap::new(),
            list: ui::util::top_list(),
            list_keys: Vec::new(),
            cache: None,
            note: None,
            busy: false,
            run: None,
            run_seq: 0,
            projects_open: ui_state::get::<bool>("pipelines.projects.open", cx).unwrap_or(true),
            show_empty_projects: false,
            _subscriptions: subscriptions,
        };
        this.sync(cx);
        this
    }

    /// The single repo this view targets, or `None` in All-projects mode.
    pub fn picked_repo(&self, cx: &App) -> Option<String> {
        match &self.fixed {
            Some((_, repo)) => Some(repo.clone()),
            None => self
                .repo_scope
                .resolve(Workspace::get(cx))
                .map(String::from),
        }
    }

    fn is_all(&self) -> bool {
        self.fixed.is_none() && self.repo_scope.is_all()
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

    fn reset_list(&mut self) {
        self.cache = None;
        self.list.reset(0);
        self.list_keys.clear();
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

    fn sync(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let session_repos: Vec<String> = w.session_repos().iter().map(|r| r.path.clone()).collect();
        let (scope, active_repos) = match &self.fixed {
            Some((scope, repo)) => (scope.clone(), vec![repo.clone()]),
            None => (
                w.scope().clone(),
                self.repo_scope
                    .repos(w)
                    .into_iter()
                    .map(String::from)
                    .collect(),
            ),
        };
        let scope_changed = scope.id() != self.scope.id();
        let repos_changed = active_repos != self.active_repos;
        let session_changed = session_repos != self.session_repos;
        self.session_repos = session_repos;
        if (scope_changed || repos_changed || self.is_all())
            && matches!(self.branch_filter, BranchFilter::Branch(_))
        {
            self.branch_filter = BranchFilter::Current;
        }
        let want_all = self.mr.is_none() && !matches!(self.branch_filter, BranchFilter::Current);
        let all_changed = want_all != self.feed_all;

        if !self.embedded && self.fixed.is_none() && self.session_repos.len() >= 2 {
            if scope_changed {
                self.project_lists.clear();
            }
            let valid: HashSet<&str> = self.session_repos.iter().map(String::as_str).collect();
            self.project_lists.retain(|r, _| valid.contains(r.as_str()));
            for repo in &self.session_repos {
                self.project_lists.entry(repo.clone()).or_insert_with(|| {
                    Interest::shared_view(
                        forge::pipelines(cx, scope.clone(), repo, None, false),
                        cx,
                    )
                });
            }
        } else {
            self.project_lists.clear();
        }

        if !scope_changed && !repos_changed && !all_changed {
            if session_changed {
                cx.notify();
            }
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

    fn refresh(&mut self, cx: &mut Context<Self>) {
        for (list, _) in self.lists.values() {
            list.refresh(cx);
        }
        for (repo, list) in &self.project_lists {
            if self.feed_all || !self.lists.contains_key(repo) {
                list.refresh(cx);
            }
        }
        if let Some(repo) = self.single_repo().map(String::from) {
            self.ensure_branches(&repo, true, cx);
        }
        if let Some(repo) = self.run.as_ref().map(|f| f.repo.clone()) {
            self.ensure_branches(&repo, true, cx);
        }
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
        let (success, failure) = match &edit {
            ForgeEdit::Run(_) => ("Pipeline started", "Could not start pipeline"),
            ForgeEdit::Pipeline { .. } => ("Pipeline updated", "Could not update pipeline"),
            ForgeEdit::Job { .. } => ("Job updated", "Could not update job"),
            ForgeEdit::Review { .. } => unreachable!(),
        };
        let done = self.scope.edit_forge(cx, repo.clone(), edit);
        kernel::spawn_entity(cx, async move |this, cx| {
            let r = done.await;
            cx.update(|cx| action_notice(&r, success, failure, cx));
            this.update(cx, |this, cx| {
                if this.scope.id() != &scope {
                    return;
                }
                this.busy = false;
                match r {
                    Ok(()) => {
                        if start {
                            this.run = None;
                        }
                        if let Some(pid) = refresh_pipeline
                            && let Some((_, _, jobs)) = this.jobs.get(&(repo.clone(), pid))
                        {
                            jobs.refresh(cx);
                        }
                    }
                    Err(e) => this.note = Some(e.to_string()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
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
            .unwrap_or_else(|| {
                format!(
                    "No forge configured for {}",
                    Workspace::get(cx).name_of(repo)
                )
            })
    }

    fn branch_matches(&self, f: &RunForm, cx: &App) -> Vec<String> {
        let query = if f.branch_filtering {
            f.branch.read(cx).value().trim().to_lowercase()
        } else {
            String::new()
        };
        self.branches
            .get(&f.repo)
            .into_iter()
            .flatten()
            .filter(|b| query.is_empty() || b.to_lowercase().contains(&query))
            .cloned()
            .collect()
    }

    fn pick_run_branch(&mut self, chosen: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.run else { return };
        f.branch_text = chosen.clone();
        f.branch_open = false;
        f.branch_filtering = false;
        f.branch_hi = None;
        let branch = f.branch.clone();
        branch.update(cx, |input, cx| input.set_value(chosen, window, cx));
        cx.notify();
    }

    fn step_run_branch(&mut self, down: bool, n: usize, cx: &mut Context<Self>) {
        let Some(f) = &mut self.run else { return };
        let last = n.saturating_sub(1);
        let hi = match (f.branch_hi, down) {
            (None, _) => 0,
            (Some(i), true) => (i + 1).min(last),
            (Some(i), false) => i.saturating_sub(1),
        };
        f.branch_hi = Some(hi);
        f.branch_scroll.scroll_to_item(hi);
        cx.notify();
    }

    pub(super) fn open_run_for(
        &mut self,
        repo: Option<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.busy || self.mr.is_some() {
            return;
        }
        let repo = repo.or_else(|| self.picked_repo(cx)).or_else(|| {
            let w = Workspace::get(cx);
            let current = w.session_current().map(String::from);
            let repos = w.session_repos();
            current
                .clone()
                .filter(|r| !self.has_setup_problem(r, cx))
                .or_else(|| {
                    repos
                        .iter()
                        .map(|r| &r.path)
                        .find(|r| !self.has_setup_problem(r, cx))
                        .cloned()
                })
                .or(current)
                .or_else(|| repos.first().map(|r| r.path.clone()))
        });
        let Some(repo) = repo else {
            return;
        };
        self.ensure_branches(&repo, true, cx);
        let listed = self
            .lists
            .get(&repo)
            .and_then(|(l, _)| Some(l.read(cx).value.as_ref()?.first()?.project.clone()));
        let st = Repo::get_in(cx, self.scope.id(), &repo).and_then(Repo::status);
        let branch = st.and_then(|s| s.branch.clone()).unwrap_or_default();
        let scope = self.scope.id().clone();
        self.run_seq += 1;
        let seq = self.run_seq;
        let form =
            self.scope.forge_read(
                cx,
                repo.clone(),
                ForgeRead::RunOptions(listed),
                |view| match view {
                    ForgeView::RunOptions(form) => Some(form),
                    _ => None,
                },
            );
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let form = form.await;
            cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if this.scope.id() != &scope || this.run_seq != seq {
                        return;
                    }
                    match form {
                        Ok(None) => {
                            this.run = None;
                            this.note = Some(this.setup_note_text(&repo, cx));
                        }
                        Ok(Some(form)) => {
                            this.note = None;
                            this.mount_run_form(repo, form, branch, window, cx);
                        }
                        Err(e) => this.note = Some(e.to_string()),
                    }
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn mount_run_form(
        &mut self,
        repo: String,
        form: PipelineRunOptions,
        branch_name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let branch = cx.new(|cx| InputState::new(window, cx).default_value(branch_name.clone()));
        let _branch = cx.subscribe_in(
            &branch,
            window,
            |this, input, e: &InputEvent, window, cx| match e {
                InputEvent::Focus => {
                    if let Some(f) = &mut this.run {
                        f.branch_open = true;
                        f.branch_filtering = false;
                        f.branch_hi = None;
                    }
                    cx.notify();
                }
                InputEvent::Change => {
                    if let Some(f) = &mut this.run {
                        let val = input.read(cx).value().to_string();
                        if val != f.branch_text {
                            f.branch_text = val;
                            f.branch_open = true;
                            f.branch_filtering = true;
                            f.branch_hi = None;
                        }
                    }
                    cx.notify();
                }
                InputEvent::Blur => {
                    if let Some(f) = &mut this.run {
                        f.branch_open = false;
                        f.branch_filtering = false;
                        f.branch_hi = None;
                    }
                    cx.notify();
                }
                InputEvent::PressEnter { .. } => {
                    let chosen = this.run.as_ref().and_then(|f| {
                        let i = f.branch_open.then_some(f.branch_hi).flatten()?;
                        this.branch_matches(f, cx).into_iter().nth(i)
                    });
                    if let Some(chosen) = chosen {
                        this.pick_run_branch(chosen, window, cx);
                    } else {
                        if let Some(f) = &mut this.run {
                            f.branch_open = false;
                            f.branch_filtering = false;
                            f.branch_hi = None;
                        }
                        cx.notify();
                    }
                }
            },
        );
        let saved_keys: Vec<String> =
            ui_state::get(&var_keys_key(&form.project), cx).unwrap_or_default();
        let vars = saved_keys
            .into_iter()
            .filter(|k| !k.trim().is_empty())
            .map(|k| {
                let key = cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder("Key")
                        .default_value(k)
                });
                let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
                let changes = [&key, &value]
                    .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
                RunVariable {
                    key,
                    value,
                    _changes: changes,
                }
            })
            .collect();
        self.run = Some(RunForm {
            repo,
            project: form.project,
            github: form.github,
            branch,
            branch_text: branch_name,
            branch_open: false,
            branch_filtering: false,
            branch_hi: None,
            branch_dismissed_at: None,
            branch_scroll: ScrollHandle::new(),
            workflows: form.workflows,
            workflow: 0,
            vars,
            _branch,
        });
    }

    fn quick_run(
        &mut self,
        repo: String,
        branch: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.read_only || self.busy || self.mr.is_some() {
            return;
        }
        let listed = self
            .lists
            .get(&repo)
            .and_then(|(l, _)| Some(l.read(cx).value.as_ref()?.first()?.project.clone()));
        let scope = self.scope.id().clone();
        self.run_seq += 1;
        let seq = self.run_seq;
        let form =
            self.scope.forge_read(
                cx,
                repo.clone(),
                ForgeRead::RunOptions(listed),
                |view| match view {
                    ForgeView::RunOptions(form) => Some(form),
                    _ => None,
                },
            );
        crate::spawn_entity_in(window, cx, async move |this, cx| {
            let form = form.await;
            cx.update(|window, cx| {
                this.update(cx, |this, cx| {
                    if this.scope.id() != &scope || this.run_seq != seq {
                        return;
                    }
                    match form {
                        Ok(None) => this.note = Some(this.setup_note_text(&repo, cx)),
                        Ok(Some(form)) if !form.github || form.workflows.len() == 1 => {
                            let workflow = form
                                .workflows
                                .first()
                                .filter(|_| form.github)
                                .map(|w| w.id.clone());
                            let input = RunPipeline {
                                project: form.project,
                                branch,
                                workflow,
                                variables: vec![],
                            };
                            this.act(repo, ForgeEdit::Run(input), None, cx);
                        }
                        Ok(Some(form)) => {
                            this.note = None;
                            this.ensure_branches(&repo, true, cx);
                            this.mount_run_form(repo, form, branch, window, cx);
                        }
                        Err(e) => this.note = Some(e.to_string()),
                    }
                    cx.notify();
                })
            })
            .ok();
        })
        .detach();
    }

    fn add_var(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let key = cx.new(|cx| InputState::new(window, cx).placeholder("Key"));
        let value = cx.new(|cx| InputState::new(window, cx).placeholder("Value"));
        if let Some(f) = &mut self.run {
            let changes = [&key, &value]
                .map(|input| cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
            f.vars.push(RunVariable {
                key,
                value,
                _changes: changes,
            });
        }
        cx.notify();
    }

    fn pick_workflow(&mut self, e: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.run else { return };
        let this = cx.weak_entity();
        let items = f.workflows.iter().enumerate();
        let menu = items.fold(Menu::default(), |menu, (i, w)| {
            let this = this.clone();
            menu.item(w.name.clone(), move |_, cx| {
                this.update(cx, |this, cx| {
                    if let Some(f) = &mut this.run {
                        f.workflow = i;
                    }
                    cx.notify();
                })
                .ok();
            })
        });
        menu.show(e.position(), window, cx);
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.run else { return };
        if let Some(var) = f.vars.iter().find(|var| var.missing_key(cx)) {
            var.key
                .clone()
                .update(cx, |field, cx| field.focus(window, cx));
            return;
        }
        let repo = f.repo.clone();
        let project = f.project.clone();
        let branch: String = f.branch.read(cx).value().trim().into();
        let workflow = f
            .workflows
            .get(f.workflow)
            .filter(|_| f.github)
            .map(|w| w.id.clone());
        let variables: Vec<(String, String)> = f
            .vars
            .iter()
            .map(|var| {
                (
                    var.key.read(cx).value().to_string(),
                    var.value.read(cx).value().to_string(),
                )
            })
            .filter(|(k, _)| !k.trim().is_empty())
            .collect();
        // Persist variable keys only; never persist values as they may be secrets.
        let keys: Vec<String> = variables
            .iter()
            .map(|(k, _)| k.trim().to_string())
            .collect();
        ui_state::set(&var_keys_key(&project), keys, cx);
        let input = RunPipeline {
            project,
            branch,
            workflow,
            variables,
        };
        self.act(repo, ForgeEdit::Run(input), None, cx);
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

    /// A small pill; while busy it shows and announces disabled and does nothing.
    fn act_button<F: Fn(&mut Self, &mut Context<Self>) + 'static>(
        &self,
        id: impl Into<ElementId>,
        label: impl Into<SharedString>,
        run: F,
        cx: &Context<Self>,
    ) -> AnyElement {
        let t = theme(cx);
        let label = label.into();
        let pill = ui::pressable(id)
            .role(Role::Button)
            .aria_label(label.clone())
            .h(theme::forge::act_button())
            .px(ui::space::MD)
            .border_1()
            .border_color(t.line)
            .rounded(radius::PILL)
            .bg(t.input)
            .text_size(text::label())
            .font_weight(FontWeight::SEMIBOLD)
            .whitespace_nowrap()
            .when(self.busy, |b| b.opacity(0.5))
            .when(!self.busy, |b| {
                b.on_hint_click(cx.listener(move |this, _, _, cx| run(this, cx)))
            })
            .child(label);
        ui::disabled(pill, self.busy)
            .test_support()
            .into_any_element()
    }

    fn toggle_projects(&mut self, cx: &mut Context<Self>) {
        self.projects_open = !self.projects_open;
        ui_state::set("pipelines.projects.open", self.projects_open, cx);
        cx.notify();
    }

    fn projects_col(&self, repos: &[RepoInfo], cx: &Context<Self>) -> impl IntoElement + use<> {
        let t = theme(cx);
        let total_running: usize = repos
            .iter()
            .map(|r| {
                self.project_lists
                    .get(&r.path)
                    .and_then(|l| l.read(cx).value.as_ref())
                    .map_or(0, |list| {
                        list.iter().filter(|p| forge::active(&p.status)).count()
                    })
            })
            .sum();
        let all_on = self.repo_scope.is_all();
        let active_single = self.picked_repo(cx);
        let all_label = if total_running > 0 {
            format!("All projects · {total_running} running")
        } else {
            "All projects".to_string()
        };
        let all_row = ui::pressable("pipelines.project.all")
            .test_support()
            .role(Role::ListItem)
            .aria_selected(all_on)
            .aria_label(all_label)
            .w_full()
            .justify_between()
            .gap(ui::space::XS)
            .px(ui::space::SM)
            .py(ui::space::XS)
            .rounded(radius::ITEM)
            .text_size(text::small())
            .bg(if all_on { t.selected } else { t.panel })
            .when(!all_on, |d| d.hover(|s| s.bg(t.hover)))
            .on_hint_click(cx.listener(|this, _, _, cx| this.set_repo_scope(RepoScope::All, cx)))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("All projects"),
            )
            .when(total_running > 0, |d| {
                d.child(
                    div()
                        .flex_none()
                        .px(ui::space::XS)
                        .rounded(radius::BADGE)
                        .bg(t.accent.opacity(0.16))
                        .text_size(text::label())
                        .text_color(t.accent)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(total_running.to_string()),
                )
            });

        let make_row = |i: usize, repo: &RepoInfo| {
            let on = !all_on && active_single.as_deref() == Some(repo.path.as_str());
            let list = self
                .project_lists
                .get(&repo.path)
                .and_then(|l| l.read(cx).value.as_ref());
            let latest = list.and_then(|l| l.first());
            let running = list.map_or(0, |l| l.iter().filter(|p| forge::active(&p.status)).count());
            let status_desc = match latest {
                Some(p) => format!("{} {}", glyph(&p.status), status_word(&p.status)),
                None => "No pipelines".to_string(),
            };
            let aria = if running > 0 {
                format!("{} · {status_desc} · {running} running", repo.name)
            } else {
                format!("{} · {status_desc}", repo.name)
            };
            let path = repo.path.clone();
            let tip = aria.clone();
            ui::pressable(("pipelines.project", i))
                .test_support()
                .role(Role::ListItem)
                .aria_selected(on)
                .aria_label(aria)
                .w_full()
                .gap(ui::space::SM)
                .px(ui::space::SM)
                .py(ui::space::XS)
                .rounded(radius::ITEM)
                .bg(if on { t.selected } else { t.panel })
                .when(!on, |d| d.hover(|s| s.bg(t.hover)))
                .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                .on_hint_click(cx.listener(move |this, _, _, cx| {
                    this.set_repo_scope(RepoScope::Pinned(path.clone()), cx);
                }))
                .child(ui::dot(latest.map_or(t.muted, |p| color(&p.status, cx))))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(text::small())
                        .font_weight(FontWeight::MEDIUM)
                        .child(repo.name.clone()),
                )
                .when(running > 0, |d| {
                    d.child(
                        div()
                            .flex_none()
                            .px(ui::space::XS)
                            .rounded(radius::BADGE)
                            .bg(t.accent.opacity(0.16))
                            .text_size(text::label())
                            .text_color(t.accent)
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(running.to_string()),
                    )
                })
        };

        let mut active_rows = Vec::new();
        let mut empty_repos = Vec::new();
        for (i, repo) in repos.iter().enumerate() {
            let on = !all_on && active_single.as_deref() == Some(repo.path.as_str());
            let empty = self
                .project_lists
                .get(&repo.path)
                .and_then(|l| l.read(cx).value.as_ref())
                .is_some_and(Vec::is_empty);
            if empty && !on {
                empty_repos.push((i, repo));
            } else {
                active_rows.push(make_row(i, repo));
            }
        }
        let empty_toggle = (!empty_repos.is_empty()).then(|| {
            let label = format!("{} without pipelines", empty_repos.len());
            ui::pressable("pipelines.projects.empty")
                .test_support()
                .role(Role::Button)
                .aria_label(label.clone())
                .w_full()
                .gap(ui::space::XS)
                .px(ui::space::SM)
                .py(ui::space::XS)
                .rounded(radius::ITEM)
                .text_size(text::label())
                .text_color(t.muted)
                .hover(|s| s.bg(t.hover).text_color(t.fg))
                .on_hint_click(cx.listener(|this, _, _, cx| {
                    this.show_empty_projects = !this.show_empty_projects;
                    cx.notify();
                }))
                .child(if self.show_empty_projects {
                    Icon::Down.size(theme::control::CHEVRON)
                } else {
                    Icon::Chevron.size(theme::control::CHEVRON)
                })
                .child(div().min_w_0().truncate().child(label))
        });
        let folded_rows = self
            .show_empty_projects
            .then(|| empty_repos.into_iter().map(|(i, repo)| make_row(i, repo)));

        ui::pane("pipelines.projects", Edge::Right, 180., 120., 320.)
            .named("Projects divider")
            .border_r_1()
            .border_color(t.line)
            .child(
                div()
                    .id("pipelines.projects")
                    .test_support()
                    .flex()
                    .flex_col()
                    .size_full()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(ui::space::XS)
                    .gap(ui::space::XXS)
                    .child(all_row)
                    .children(active_rows)
                    .children(empty_toggle)
                    .children(folded_rows.into_iter().flatten()),
            )
    }

    fn branch_picker(&self, repo: &str, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let t = theme(cx);
        let picked = match &self.branch_filter {
            BranchFilter::Branch(b) => Some(b.clone()),
            _ => None,
        };
        let label: SharedString = picked
            .clone()
            .unwrap_or_else(|| "Branch".to_string())
            .into();
        let mut names = self.branches.get(repo).cloned().unwrap_or_default();
        if let Some((list, _)) = self.lists.get(repo)
            && let Some(pipelines) = &list.read(cx).value
        {
            for p in pipelines {
                if !p.ref_.is_empty() && !names.iter().any(|b| b == &p.ref_) {
                    names.push(p.ref_.clone());
                }
            }
        }
        let this = cx.weak_entity();
        let mut menu = DrawnMenu::default()
            .item("All branches", {
                let this = this.clone();
                move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.set_branch_filter(BranchFilter::All, cx);
                    })
                    .ok();
                }
            })
            .checked(matches!(self.branch_filter, BranchFilter::All));
        if !names.is_empty() {
            menu = menu.separator();
        }
        for name in names {
            let checked = picked.as_deref() == Some(name.as_str());
            let this = this.clone();
            let chosen = name.clone();
            menu = menu
                .item(name, move |_, cx| {
                    this.update(cx, |this, cx| {
                        this.set_branch_filter(BranchFilter::Branch(chosen.clone()), cx);
                    })
                    .ok();
                })
                .checked(checked);
        }
        let tip = label.clone();
        let trigger = ui::pressable_shrink("pipelines.branch")
            .test_support()
            .role(Role::Button)
            .aria_label(label.clone())
            .h(ui::theme::segment::height())
            .max_w(theme::forge::branch_max())
            .px(ui::space::SM)
            .gap(ui::space::XS)
            .rounded(radius::ITEM)
            .bg(if picked.is_some() { t.selected } else { t.card })
            .text_size(text::small())
            .font_weight(FontWeight::MEDIUM)
            .text_color(if picked.is_some() { t.fg } else { t.muted })
            .hover(|s| s.bg(t.hover).text_color(t.fg))
            .tooltip(move |w, cx| Tooltip::new(tip.clone()).build(w, cx))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(label.clone().test_text(label)),
            )
            .child(Icon::Down.size(theme::control::CHEVRON));
        menu.button("pipelines.branch.menu", trigger, window, cx)
            .into_any_element()
    }

    fn bar(
        &self,
        note: Option<String>,
        off: bool,
        has_projects: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let scope_opts = [(Some(false), "Current"), (Some(true), "All")];
        let status_opts = [
            (StatusFilter::All, "All"),
            (StatusFilter::Running, "Running"),
            (StatusFilter::Failed, "Failed"),
        ];
        let note = note.unwrap_or_default();
        let tip = note.clone();
        let this = cx.weak_entity();
        let projects_toggle = has_projects.then(|| {
            let label = if self.projects_open {
                "Hide projects"
            } else {
                "Show projects"
            };
            ui::titled(
                ui::icon_button(
                    "pipelines.projects.toggle",
                    Icon::PanelLeft.size(theme::control::SMALL_ICON),
                    cx,
                ),
                label,
            )
            .test_support()
            .on_hint_click(cx.listener(|this, _, _, cx| this.toggle_projects(cx)))
        });
        let inline_picker = ((self.embedded || (has_projects && !self.projects_open))
            && self.fixed.is_none())
        .then(|| {
            let this = this.clone();
            ui::repo_picker(
                "pipelines.repo",
                &self.repo_scope,
                true,
                move |scope, _, cx| {
                    this.update(cx, |this, cx| this.set_repo_scope(scope, cx))
                        .ok();
                },
                window,
                cx,
            )
        });
        let single = self.single_repo().map(String::from);
        let branch_picker = (self.mr.is_none())
            .then(|| single.as_deref().map(|r| self.branch_picker(r, window, cx)))
            .flatten();
        let current_branch = single.as_deref().and_then(|repo| {
            Repo::get_in(cx, self.scope.id(), repo)
                .and_then(Repo::status)
                .and_then(|s| s.branch.clone())
        });
        let scope_value = match self.branch_filter {
            BranchFilter::Current => Some(false),
            BranchFilter::All => Some(true),
            BranchFilter::Branch(_) => None,
        };
        let scope_this = cx.weak_entity();
        let status_this = cx.weak_entity();
        div()
            .flex()
            .flex_wrap()
            .flex_none()
            .items_center()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .children(projects_toggle)
            .children(inline_picker.flatten())
            .when(self.mr.is_none(), |d| {
                d.child(ui::segmented(
                    "pipelines.scope",
                    &scope_opts,
                    scope_value,
                    move |all, _, cx| {
                        let next = match all {
                            Some(true) => BranchFilter::All,
                            _ => BranchFilter::Current,
                        };
                        scope_this
                            .update(cx, |this, cx| this.set_branch_filter(next, cx))
                            .ok();
                    },
                    cx,
                ))
                .children(branch_picker)
                .child(ui::segmented(
                    "pipelines.status",
                    &status_opts,
                    self.status_filter,
                    move |status, _, cx| {
                        status_this
                            .update(cx, |this, cx| {
                                if this.status_filter != status {
                                    this.status_filter = status;
                                    this.reset_list();
                                    this.prefetch_visible_jobs(cx);
                                    cx.notify();
                                }
                            })
                            .ok();
                    },
                    cx,
                ))
            })
            .child(
                div()
                    .id("pipelines.note")
                    .test_support()
                    .aria_label(note.clone())
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(t.error)
                    .when(!note.is_empty(), |d| {
                        d.tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
                    })
                    .child(note),
            )
            .when(self.mr.is_none() && !self.read_only, |d| {
                let quick = single.clone().zip(current_branch).map(|(repo, branch)| {
                    let off = off || self.busy;
                    let label = format!("▶ Run {branch}");
                    let btn = ui::primary_button("pipelines.runCurrent", label.clone(), cx)
                        .aria_label(label)
                        .when(off, |b| b.opacity(0.5))
                        .when(!off, |b| {
                            let (repo, branch) = (repo.clone(), branch.clone());
                            b.on_hint_click(cx.listener(move |this, _, window, cx| {
                                this.quick_run(repo.clone(), branch.clone(), window, cx);
                            }))
                        });
                    ui::disabled(btn, off).test_support()
                });
                let run_off = off || self.busy;
                let run = ui::button("pipelines.run", "Run…", cx)
                    .when(run_off, |b| b.opacity(0.5))
                    .when(!run_off, |b| {
                        b.on_hint_click(cx.listener(|this, _, window, cx| {
                            let target = this.picked_repo(cx);
                            this.open_run_for(target, window, cx);
                        }))
                    });
                d.children(quick)
                    .child(ui::disabled(run, run_off).test_support())
            })
            .child(
                ui::icon_button("pipelines.refresh", Icon::Refresh, cx)
                    .test_support()
                    .tooltip(|window, cx| Tooltip::new("Refresh").build(window, cx))
                    .on_hint_click(cx.listener(|this, _, _, cx| this.refresh(cx))),
            )
    }

    fn form(
        &self,
        f: &RunForm,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let branch_text = f.branch.read(cx).value().to_string();
        let blank = branch_text.trim().is_empty();
        let can_submit = !self.busy && !blank && (!f.github || !f.workflows.is_empty());
        let has_invalid_key = f.vars.iter().any(|var| var.missing_key(cx));
        let field = |label: &'static str, e: AnyElement| {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .max_w_full()
                .gap(ui::space::XS)
                .child(div().flex_none().child(label))
                .child(e)
        };
        let (session_repos, current_name) = {
            let w = Workspace::get(cx);
            (
                w.session_repos().to_vec(),
                SharedString::from(w.name_of(&f.repo).to_owned()),
            )
        };
        let project_picker = (self.fixed.is_none() && session_repos.len() >= 2).then(|| {
            let this = cx.weak_entity();
            let mut menu = DrawnMenu::default();
            for repo in &session_repos {
                let checked = repo.path == f.repo;
                let path = repo.path.clone();
                let this = this.clone();
                menu = menu
                    .item(repo.name.clone(), move |window, cx| {
                        this.update(cx, |this, cx| {
                            this.open_run_for(Some(path.clone()), window, cx);
                        })
                        .ok();
                    })
                    .checked(checked);
            }
            let tip = current_name.clone();
            let trigger = ui::pressable_shrink("run.project")
                .test_support()
                .role(Role::ComboBox)
                .aria_value(current_name.clone())
                .max_w(theme::forge::run_project_max())
                .gap(ui::space::XS)
                .h(theme::forge::sub_row())
                .px(ui::space::MD)
                .border_1()
                .border_color(t.line)
                .rounded(radius::ITEM)
                .bg(t.input)
                .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                .child(
                    div()
                        .min_w_0()
                        .truncate()
                        .child(current_name.clone().test_text(current_name)),
                )
                .child(Icon::Down.size(theme::control::SMALL_ICON));
            field(
                "Project",
                menu.button("run.project.menu", trigger, window, cx)
                    .into_any_element(),
            )
        });

        let matching_branches: Vec<String> = if f.branch_open {
            self.branch_matches(f, cx)
        } else {
            vec![]
        };
        let n_branches = matching_branches.len();
        let hi = f.branch_hi;
        let branch_field = div()
            .relative()
            .flex()
            .items_center()
            .gap(ui::space::XXS)
            .capture_action(cx.listener(|this, _: &Escape, _, cx| {
                if let Some(f) = &mut this.run
                    && f.branch_open
                {
                    f.branch_open = false;
                    f.branch_filtering = false;
                    f.branch_hi = None;
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .when(n_branches > 0, |d| {
                d.capture_action(cx.listener(move |this, _: &MoveDown, _, cx| {
                    this.step_run_branch(true, n_branches, cx);
                    cx.stop_propagation();
                }))
                .capture_action(cx.listener(move |this, _: &MoveUp, _, cx| {
                    this.step_run_branch(false, n_branches, cx);
                    cx.stop_propagation();
                }))
            })
            .child(
                Input::new(&f.branch)
                    .id("run.branch")
                    .small()
                    .w(theme::forge::run_branch()),
            )
            .child(
                ui::icon_button(
                    "run.branch.toggle",
                    Icon::Down.size(theme::control::SMALL_ICON),
                    cx,
                )
                .test_support()
                .tooltip(|w, cx| Tooltip::new("Choose branch").build(w, cx))
                .on_hint_click(cx.listener(|this, e: &ClickEvent, window, cx| {
                    if let Some(f) = &mut this.run {
                        let down = match e {
                            ClickEvent::Mouse(m) => Some(m.down.position),
                            _ => None,
                        };
                        if down.is_some() && f.branch_dismissed_at.take() == down {
                            return;
                        }
                        f.branch_open = !f.branch_open;
                        f.branch_filtering = false;
                        f.branch_hi = None;
                        if f.branch_open {
                            f.branch.update(cx, |input, cx| input.focus(window, cx));
                        }
                    }
                    cx.notify();
                })),
            )
            .when(n_branches > 0, |d| {
                let rows = matching_branches.into_iter().enumerate().map(|(i, name)| {
                    let chosen = name.clone();
                    ui::pressable(("run.branch.item", i))
                        .test_support()
                        .aria_label(name.clone())
                        .h(theme::forge::sub_row())
                        .px(ui::space::MD)
                        .rounded(radius::ITEM)
                        .map(|r| match hi == Some(i) {
                            true => r.bg(t.selected),
                            false => r.hover(|s| s.bg(t.hover)),
                        })
                        .child(div().min_w_0().truncate().child(name))
                        .on_hint_click(cx.listener(move |this, _, window, cx| {
                            this.pick_run_branch(chosen.clone(), window, cx);
                        }))
                });
                d.child(deferred(
                    ui::glass(div(), cx)
                        .bg(t.code)
                        .id("run.branch.list")
                        .test_support()
                        .occlude()
                        .on_mouse_down_out(cx.listener(|this, e: &MouseDownEvent, _, cx| {
                            if let Some(f) = &mut this.run
                                && f.branch_open
                            {
                                f.branch_open = false;
                                f.branch_filtering = false;
                                f.branch_hi = None;
                                f.branch_dismissed_at = Some(e.position);
                                cx.notify();
                            }
                        }))
                        .absolute()
                        .top_full()
                        .left_0()
                        .w(theme::forge::run_branch())
                        .mt(ui::space::XS)
                        .p(ui::space::XS)
                        .max_h(theme::forge::branch_menu_max())
                        .overflow_y_scroll()
                        .track_scroll(&f.branch_scroll)
                        .text_size(text::small())
                        .children(rows),
                ))
            });

        let workflow: SharedString = f
            .workflows
            .get(f.workflow)
            .map_or("".into(), |w| w.name.clone().into());
        let vars = f.vars.iter().enumerate().map(|(i, var)| {
            let missing = var.missing_key(cx);
            div()
                .flex()
                .items_start()
                .gap(ui::space::XS)
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(ui::space::XS)
                        .child(
                            Input::new(&var.key)
                                .id(("run.key", i))
                                .small()
                                .w(theme::forge::run_var()),
                        )
                        .when(missing, |d| {
                            d.child(
                                div()
                                    .id(("run.key.error", i))
                                    .test_support()
                                    .aria_label("Enter a key for this value")
                                    .text_color(t.error)
                                    .child("Key required"),
                            )
                        }),
                )
                .child(
                    Input::new(&var.value)
                        .id(("run.value", i))
                        .small()
                        .w(theme::forge::run_var()),
                )
                .child(
                    ui::icon_button(
                        ("run.remove", i),
                        Icon::Close.size(theme::control::SMALL_ICON),
                        cx,
                    )
                    .test_support()
                    .tooltip(|window, cx| Tooltip::new("Remove").build(window, cx))
                    .on_hint_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = &mut this.run {
                            f.vars.remove(i);
                        }
                        cx.notify();
                    })),
                )
        });
        let fields = div()
            .flex()
            .flex_wrap()
            .items_center()
            .min_w_0()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .children(project_picker)
            .child(field("Branch", branch_field.into_any_element()))
            .when(f.github, |d| {
                let tip = workflow.clone();
                let pick = ui::pressable_shrink("run.workflow")
                    .test_support()
                    .role(Role::ComboBox)
                    .aria_value(workflow.clone())
                    .max_w(theme::forge::workflow_max())
                    .gap(ui::space::XS)
                    .h(theme::forge::sub_row())
                    .px(ui::space::MD)
                    .border_1()
                    .border_color(t.line)
                    .rounded(radius::ITEM)
                    .bg(t.input)
                    .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                    .on_hint_click(
                        cx.listener(|this, e, window, cx| this.pick_workflow(e, window, cx)),
                    )
                    .child(div().min_w_0().truncate().child(workflow))
                    .child(Icon::Down.size(theme::control::SMALL_ICON));
                d.child(field("Workflow", pick.into_any_element()))
            })
            .children(vars);
        let footer = div()
            .flex()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(ui::space::SM)
            .px(ui::space::MD)
            .py(ui::space::SM)
            .child(
                ui::icon_button("run.add", Icon::Plus.size(theme::control::SMALL_ICON), cx)
                    .test_support()
                    .child(if f.github { "Input" } else { "Variable" })
                    .on_hint_click(cx.listener(|this, _, window, cx| this.add_var(window, cx))),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_end()
                    .gap(ui::space::SM)
                    .child(
                        ui::disabled(
                            ui::primary_button("run.start", "Run", cx)
                                .when(!can_submit || has_invalid_key, |b| b.opacity(0.5))
                                .when(can_submit, |b| {
                                    b.tab_index(0).on_hint_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.start(window, cx);
                                        },
                                    ))
                                }),
                            !can_submit,
                        )
                        .test_support(),
                    )
                    .child(
                        ui::button("run.cancel", "Cancel", cx)
                            .test_support()
                            .on_hint_click(cx.listener(|this, _, _, cx| {
                                this.run = None;
                                cx.notify();
                            })),
                    ),
            )
            .into_any_element();
        div()
            .id("run.form")
            .test_support()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .min_h_0()
            .max_h(relative(0.6))
            .overflow_hidden()
            .border_b_1()
            .border_color(t.line)
            .text_size(text::small())
            .child(ui::pinned(fields, footer, cx))
    }

    fn row(
        &self,
        repo: &str,
        repo_chip: Option<String>,
        row_id: ElementId,
        p: &Pipeline,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sha = p.sha.get(..8).unwrap_or(&p.sha).to_string();
        let end = p.finished.unwrap_or_else(now);
        let dur_text = p.started.map(|s| took(Some((end - s).max(0) as u64)));
        let mut meta = p.source.clone();
        if p.created > 0 {
            meta.push_str(&format!(" · {}", util::when(p.created)));
        }
        if let Some(d) = dur_text.as_deref() {
            meta.push_str(&format!(" · {d}"));
        }
        let status_text = status_label(p);
        let subject = self
            .subjects
            .get(&(repo.to_string(), p.sha.clone()))
            .and_then(|s| s.clone());
        let failed = p.status == PipelineStatus::Failed;
        let github = self
            .hosts
            .get(repo)
            .and_then(|hosts| hosts.read(cx).value.as_ref())
            .is_some_and(|hosts| hosts.github.contains(&p.project.host));
        let retry_failed = github && p.retryable && failed;
        let button = |id: &'static str, label: &'static str, a: PipelineAction| {
            let (repo, project, n) = (repo.to_string(), p.project.clone(), p.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.pipeline_action(repo.clone(), project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        let key = (repo.to_string(), p.id);
        let is_expanded = self.expanded.contains(&key);
        let manual_jobs: Vec<Job> = self
            .jobs
            .get(&key)
            .and_then(|(_, _, j)| j.read(cx).value.as_ref())
            .into_iter()
            .flatten()
            .flat_map(|stage| stage.jobs.iter())
            .filter(|j| j.playable)
            .cloned()
            .collect();
        let play_buttons = (!self.read_only).then(|| {
            manual_jobs.into_iter().map(|j| {
                let (repo, project, pid, jid) = (repo.to_string(), p.project.clone(), p.id, j.id);
                let run = move |this: &mut Self, cx: &mut Context<Self>| {
                    this.job_action(repo.clone(), pid, project.clone(), jid, JobAction::Play, cx)
                };
                self.act_button(("pipeline.play", j.id), format!("▶ {}", j.name), run, cx)
            })
        });
        let subject_part = subject
            .as_deref()
            .map(|s| format!(" {s}"))
            .unwrap_or_default();
        let chip_part = repo_chip
            .as_deref()
            .map(|r| format!(" [{r}]"))
            .unwrap_or_default();
        let aria = format!(
            "{}#{} {} {status_text} {sha} {meta}{subject_part}{chip_part}",
            glyph(&p.status),
            p.id,
            p.ref_,
        );
        let row_tip = match &subject {
            Some(s) => format!(
                "#{} {} · {status_text} · {sha} · {meta} · {s}",
                p.id, p.ref_
            ),
            None => format!("#{} {} · {status_text} · {sha} · {meta}", p.id, p.ref_),
        };
        let toggle_repo = repo.to_string();
        let p1 = p.clone();
        div()
            .id(row_id)
            .test_support()
            .role(Role::ListItem)
            .aria_label(aria)
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XS)
            .px(ui::space::MD)
            .py(ui::space::XS)
            .border_b_1()
            .border_color(t.line.opacity(0.4))
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("toggle")
                    .test_support()
                    .flex()
                    .items_center()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .gap(ui::space::SM)
                    .px(ui::space::XS)
                    .tooltip(move |w, cx| tooltip(row_tip.clone(), w, cx))
                    .on_hint_click(
                        cx.listener(move |this, _, _, cx| this.toggle(&toggle_repo, &p1, cx)),
                    )
                    .child(match is_expanded {
                        true => Icon::Down.size(theme::control::SMALL_ICON),
                        false => Icon::Chevron.size(theme::control::SMALL_ICON),
                    })
                    .child(
                        div()
                            .flex_none()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(&p.status, cx))
                            .child(glyph(&p.status)),
                    )
                    .children(repo_chip.map(|r| ui::repo_chip(r, cx)))
                    .child(
                        div()
                            .flex_none()
                            .whitespace_nowrap()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(format!("#{}", p.id)),
                    )
                    .child(
                        div()
                            .flex_none()
                            .max_w(theme::forge::branch_max())
                            .truncate()
                            .child(p.ref_.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(text::small())
                            .text_color(t.muted)
                            .children(subject),
                    )
                    .when_some(dur_text, |d, dur| {
                        d.child(
                            div()
                                .flex_none()
                                .font_family(theme::mono(cx))
                                .text_size(text::label())
                                .text_color(t.muted)
                                .child(dur),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .flex_none()
                    .items_center()
                    .gap(ui::space::XXS)
                    .children(play_buttons.into_iter().flatten())
                    .when(!self.read_only && retry_failed, |d| {
                        d.child(button(
                            "retry-failed",
                            "Retry Failed",
                            PipelineAction::RetryFailed,
                        ))
                    })
                    .when(!self.read_only && p.retryable, |d| {
                        d.child(button("retry", "Retry", PipelineAction::Retry))
                    })
                    .when(!self.read_only && p.cancellable, |d| {
                        d.child(button("cancel", "Cancel", PipelineAction::Cancel))
                    }),
            )
    }

    fn job(
        &self,
        repo: &str,
        p: &Pipeline,
        j: &Job,
        inline_stage: Option<(usize, &Stage)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let duration = took(j.duration);
        let doc = DocRef::Job {
            repo: repo.to_string(),
            project: p.project.clone(),
            pipeline: Some(p.id),
            id: j.id,
            name: j.name.clone(),
        };
        let loc = Location {
            repo: repo.to_string(),
            rev: None,
            path: String::new(),
            line: None,
            doc: Some(doc),
        };
        let scope = self.scope.id().clone();
        let button = |id: &'static str, label: &'static str, a: JobAction| {
            let (repo, project, pid, n) = (repo.to_string(), p.project.clone(), p.id, j.id);
            let run = move |this: &mut Self, cx: &mut Context<Self>| {
                this.job_action(repo.clone(), pid, project.clone(), n, a.clone(), cx)
            };
            self.act_button(id, label, run, cx)
        };
        let indent = if inline_stage.is_some() {
            ui::space::XL
        } else {
            ui::space::XXL
        };
        let inline_name = inline_stage.filter(|(_, g)| !g.name.eq_ignore_ascii_case(&j.name));
        let stage_prefix = inline_name.map(|(i, g)| {
            div()
                .id(("stage", i))
                .test_support()
                .aria_label(format!("{}{}", glyph(&g.status), g.name))
                .flex_none()
                .text_size(text::small())
                .text_color(t.muted)
                .child(format!("{} /", g.name))
        });
        let mut job_tip = match inline_name {
            Some((_, g)) => format!("{} / {} · {}", g.name, j.name, name(&j.status)),
            None => format!("{} · {}", j.name, name(&j.status)),
        };
        if !duration.is_empty() {
            job_tip.push_str(" · ");
            job_tip.push_str(&duration);
        }
        div()
            .id(("job", j.id))
            .test_support()
            .role(Role::ListItem)
            .aria_label(format!("{}{} {duration}", glyph(&j.status), j.name))
            .flex()
            .items_center()
            .min_w_0()
            .overflow_hidden()
            .gap(ui::space::XXS)
            .h(ui::theme::control::height())
            .pl(indent)
            .pr(ui::space::MD)
            .hover(|s| s.bg(t.hover))
            .child(
                div()
                    .id("open")
                    .test_support()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .h_full()
                    .items_center()
                    .gap(ui::space::SM)
                    .px(ui::space::XS)
                    .tooltip(move |w, cx| tooltip(job_tip.clone(), w, cx))
                    .on_hint_click(move |_, w, cx| {
                        if Workspace::get(cx).scope().id() == &scope {
                            nav::visit(cx, &loc);
                            crate::dock::open_companion(loc.clone().into(), true, w, cx);
                        }
                    })
                    .child(status(&j.status, cx))
                    .children(stage_prefix)
                    .child(div().min_w_0().truncate().child(j.name.clone()))
                    .when(j.allow_failure, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .px(ui::space::SM)
                                .border_1()
                                .border_color(t.line)
                                .rounded(radius::KBD)
                                .text_size(text::label())
                                .text_color(t.warning)
                                .whitespace_nowrap()
                                .child("allowed to fail"),
                        )
                    })
                    .child(ui::metric(duration, theme::forge::dur_min(), cx).text_color(t.muted)),
            )
            .when(!self.read_only && j.playable, |d| {
                d.child(button("play", "Play", JobAction::Play))
            })
            .when(!self.read_only && j.retryable, |d| {
                d.child(button("retry", "Retry", JobAction::Retry))
            })
            .when(!self.read_only && j.cancellable, |d| {
                d.child(button("cancel", "Cancel", JobAction::Cancel))
            })
    }

    fn expanded(
        &self,
        repo: &str,
        jobs_id: ElementId,
        p: &Pipeline,
        jobs: &Resource<Vec<Stage>>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let t = theme(cx);
        let sub = || {
            div()
                .flex()
                .items_center()
                .min_w_0()
                .overflow_hidden()
                .gap(ui::space::SM)
                .h(theme::forge::sub_row())
                .pl(ui::space::XL)
                .pr(ui::space::MD)
                .text_size(text::small())
        };
        let error = jobs
            .error
            .as_ref()
            .filter(|_| self.scope.is_connected() || jobs.value.is_none());
        let rows: Vec<AnyElement> = match (&jobs.value, error) {
            (_, Some(e)) => {
                let tip = e.clone();
                vec![
                    sub()
                        .text_color(t.error)
                        .child(
                            div()
                                .id(("jobs.error", p.id))
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                                .child(e.clone()),
                        )
                        .into_any_element(),
                ]
            }
            (None, None) => vec![
                sub()
                    .text_color(t.muted)
                    .child("Loading…")
                    .into_any_element(),
            ],
            (Some(stages), None) if stages.is_empty() => vec![
                sub()
                    .id(("jobs.empty", p.id))
                    .test_support()
                    .aria_label("No jobs yet")
                    .text_color(t.muted)
                    .child("No jobs yet")
                    .into_any_element(),
            ],
            (Some(stages), None) => stages
                .iter()
                .enumerate()
                .flat_map(|(i, g)| {
                    if let [only] = g.jobs.as_slice() {
                        return vec![self.job(repo, p, only, Some((i, g)), cx).into_any_element()];
                    }
                    let tip = g.name.clone();
                    let stage = sub()
                        .id(("stage", i))
                        .test_support()
                        .aria_label(format!("{}{}", glyph(&g.status), g.name))
                        .text_color(t.muted)
                        .font_weight(FontWeight::SEMIBOLD)
                        .tooltip(move |w, cx| tooltip(tip.clone(), w, cx))
                        .child(
                            div()
                                .flex_none()
                                .text_color(color(&g.status, cx))
                                .child(glyph(&g.status)),
                        )
                        .child(div().flex_1().min_w_0().truncate().child(g.name.clone()))
                        .when(g.jobs.is_empty(), |d| {
                            d.child(div().flex_none().whitespace_nowrap().child("0 jobs"))
                        });
                    let mut out = Vec::with_capacity(1 + g.jobs.len());
                    out.push(stage.into_any_element());
                    out.extend(
                        g.jobs
                            .iter()
                            .map(|j| self.job(repo, p, j, None, cx).into_any_element()),
                    );
                    out
                })
                .collect(),
        };
        div().id(jobs_id).children(rows)
    }

    fn matches_filters(&self, p: &Pipeline) -> bool {
        if !self.status_filter.matches(&p.status) {
            return false;
        }
        if let BranchFilter::Branch(branch) = &self.branch_filter
            && &p.ref_ != branch
        {
            return false;
        }
        true
    }

    fn cached_rows(&mut self, cx: &App) -> Rc<Vec<CachedPipeline>> {
        if let Some(cached) = &self.cache {
            return cached.clone();
        }
        let rows: Vec<CachedPipeline> = if self.is_all() {
            let mut merged: Vec<(String, Pipeline)> = Vec::new();
            for repo in &self.active_repos {
                if let Some((list, _)) = self.lists.get(repo)
                    && let Some(items) = &list.read(cx).value
                {
                    merged.extend(items.iter().cloned().map(|p| (repo.clone(), p)));
                }
            }
            merged
                .sort_by(|(_, a), (_, b)| b.created.cmp(&a.created).then_with(|| b.id.cmp(&a.id)));
            let workspace = Workspace::get(cx);
            let mut seen_ids = HashSet::new();
            merged
                .into_iter()
                .filter(|(_, p)| self.matches_filters(p))
                .enumerate()
                .map(|(ix, (repo, pipeline))| {
                    let unique = seen_ids.insert(pipeline.id);
                    let row_id: ElementId = if unique {
                        ("pipeline", pipeline.id).into()
                    } else {
                        SharedString::from(format!("pipeline.{ix}.{}", pipeline.id)).into()
                    };
                    let jobs_id: ElementId = if unique {
                        ("jobs", pipeline.id).into()
                    } else {
                        SharedString::from(format!("jobs.{ix}.{}", pipeline.id)).into()
                    };
                    let chip = Some(workspace.name_of(&repo).to_string());
                    CachedPipeline {
                        repo,
                        chip,
                        row_id,
                        jobs_id,
                        pipeline,
                    }
                })
                .collect()
        } else {
            let repo = &self.active_repos[0];
            self.lists
                .get(repo)
                .and_then(|(l, _)| l.read(cx).value.as_ref())
                .into_iter()
                .flatten()
                .filter(|p| self.matches_filters(p))
                .map(|p| CachedPipeline {
                    repo: repo.clone(),
                    chip: None,
                    row_id: ("pipeline", p.id).into(),
                    jobs_id: ("jobs", p.id).into(),
                    pipeline: p.clone(),
                })
                .collect()
        };
        let rows = Rc::new(rows);
        self.cache = Some(rows.clone());
        rows
    }

    fn render_list(&mut self, rows: Rc<Vec<CachedPipeline>>, cx: &mut Context<Self>) -> AnyElement {
        let keys: Vec<PipelineListKey> = rows
            .iter()
            .map(|item| {
                let key = (item.repo.clone(), item.pipeline.id);
                let is_expanded = self.expanded.contains(&key);
                let (jobs_at, jobs_err) = if is_expanded {
                    self.jobs
                        .get(&key)
                        .map(|(_, _, j)| {
                            let r = j.read(cx);
                            let err = r.error.is_some()
                                && (self.scope.is_connected() || r.value.is_none());
                            (r.at, err)
                        })
                        .unwrap_or((None, false))
                } else {
                    (None, false)
                };
                (key.0, key.1, is_expanded, jobs_at, jobs_err)
            })
            .collect();
        ui::util::sync_list(&self.list, &mut self.list_keys, keys);
        let me = cx.weak_entity();
        list(self.list.clone(), move |ix, _, cx| {
            let Some(item) = rows.get(ix) else {
                return div().into_any_element();
            };
            me.upgrade()
                .map(|me| {
                    me.update(cx, |this, cx| {
                        let row = this
                            .row(
                                &item.repo,
                                item.chip.clone(),
                                item.row_id.clone(),
                                &item.pipeline,
                                cx,
                            )
                            .into_any_element();
                        let key = (item.repo.clone(), item.pipeline.id);
                        let jobs = this
                            .expanded
                            .contains(&key)
                            .then(|| this.jobs.get(&key))
                            .flatten()
                            .map(|(_, _, j)| {
                                this.expanded(
                                    &item.repo,
                                    item.jobs_id.clone(),
                                    &item.pipeline,
                                    j.read(cx),
                                    cx,
                                )
                                .into_any_element()
                            });
                        div().w_full().child(row).children(jobs).into_any_element()
                    })
                })
                .unwrap_or_else(|| div().into_any_element())
        })
        .size_full()
        .py(ui::space::XS)
        .into_any_element()
    }

    fn single_placeholder(
        &self,
        repo: &str,
        has_list: bool,
        list_empty: bool,
        error: Option<String>,
        setup: Option<String>,
        cx: &App,
    ) -> AnyElement {
        let t = theme(cx);
        let can_setup = !self.read_only && self.scope.id().is_local();
        let placeholder = match (has_list, list_empty, error, setup) {
            (false, _, _, Some(s)) if !can_setup => note("pipelines.setup", &s, t.muted),
            (false, _, _, Some(s)) => {
                setup_note("pipelines.setup", "pipelines.settings", s, repo.into(), cx)
            }
            (false, _, Some(e), None) => {
                let settings = can_setup && e.ends_with("in Settings");
                let target = repo.to_string();
                div()
                    .id("pipelines.error")
                    .test_support()
                    .aria_label(e.clone())
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(ui::space::MD)
                    .px(ui::space::XL)
                    .py(ui::space::LG)
                    .text_color(t.error)
                    .child(e)
                    .when(settings, |d| {
                        d.child(
                            ui::button("pipelines.settings", "Open Settings", cx)
                                .test_support()
                                .text_color(t.fg)
                                .on_hint_click(move |_, _, cx| {
                                    settings::open_repo(cx, "repository", target.clone());
                                }),
                        )
                    })
                    .into_any_element()
            }
            (false, _, None, None) => note("pipelines.note", "Loading…", t.muted),
            (true, true, ..) => note("pipelines.note", "No pipelines", t.muted),
            (true, false, ..) => note("pipelines.note", "No matching pipelines", t.muted),
        };
        div()
            .id("pipelines.empty")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .py(ui::space::XS)
            .child(placeholder)
            .into_any_element()
    }
}

impl Render for Pipelines {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let t = theme(cx);
        let w = Workspace::get(cx);
        let session_repos = w.session_repos().to_vec();
        let show_col = !self.embedded && self.fixed.is_none() && session_repos.len() >= 2;

        if self.active_repos.is_empty() {
            return note("pipelines.note", "No repository", t.muted);
        }

        let (body, bar_note, setup_off) = if self.is_all() {
            let mut any_loading = false;
            let mut any_unfiltered = false;
            let mut first_error: Option<String> = None;
            for repo in &self.active_repos {
                if let Some((list, _)) = self.lists.get(repo) {
                    let l = list.read(cx);
                    if l.loading() && l.value.is_none() {
                        any_loading = true;
                    }
                    if let Some(items) = &l.value {
                        if !items.is_empty() {
                            any_unfiltered = true;
                        }
                    } else if let Some(err) = &l.error
                        && first_error.is_none()
                    {
                        first_error = Some(err.clone());
                    }
                }
            }
            let rows = self.cached_rows(cx);
            let body = if rows.is_empty() {
                ui::util::sync_list(&self.list, &mut self.list_keys, Vec::new());
                let msg = if !any_unfiltered && any_loading {
                    "Loading…"
                } else if any_unfiltered {
                    "No matching pipelines"
                } else {
                    "No pipelines"
                };
                div()
                    .flex_1()
                    .min_h_0()
                    .py(ui::space::XS)
                    .child(note("pipelines.note", msg, t.muted))
                    .into_any_element()
            } else {
                self.render_list(rows, cx)
            };
            (body, self.note.clone().or(first_error), false)
        } else {
            let repo = self.active_repos[0].clone();
            let (has_list, list_empty, error) = self
                .lists
                .get(&repo)
                .map(|(l, _)| {
                    let l = l.read(cx);
                    (
                        l.value.is_some(),
                        l.value.as_ref().is_none_or(Vec::is_empty),
                        l.error.clone(),
                    )
                })
                .unwrap_or((false, true, None));
            let setup = self
                .hosts
                .get(&repo)
                .filter(|_| !has_list)
                .and_then(|hosts| hosts.read(cx).value.as_ref()?.setup.clone());
            let rows = (has_list && !list_empty).then(|| self.cached_rows(cx));
            let body = if let Some(rows) = rows.filter(|r| !r.is_empty()) {
                self.render_list(rows, cx)
            } else {
                ui::util::sync_list(&self.list, &mut self.list_keys, Vec::new());
                self.single_placeholder(
                    &repo,
                    has_list,
                    list_empty,
                    error.clone(),
                    setup.clone(),
                    cx,
                )
            };
            let bar_note = self
                .note
                .clone()
                .or_else(|| has_list.then_some(error).flatten());
            (body, bar_note, setup.is_some())
        };

        let main = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(self.bar(bar_note, setup_off, show_col, window, cx))
            .children(self.run.as_ref().map(|f| self.form(f, window, cx)))
            .child(
                div()
                    .id("pipelines.body")
                    .test_support()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(body),
            );

        div()
            .flex()
            .size_full()
            .min_w_0()
            .min_h_0()
            .when(show_col && self.projects_open, |d| {
                d.child(self.projects_col(&session_repos, cx))
            })
            .child(main)
            .into_any_element()
    }
}

/// A status glyph in its color, the status as its tooltip.
pub(super) fn status(s: &PipelineStatus, cx: &App) -> impl IntoElement + use<> {
    let tip = name(s);
    div()
        .id("status")
        .flex_none()
        .text_color(color(s, cx))
        .tooltip(move |window, cx| Tooltip::new(tip.clone()).build(window, cx))
        .child(glyph(s))
}
