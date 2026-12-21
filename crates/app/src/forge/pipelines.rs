use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

use detached_core::types::{
    Branches, JobAction, Pipeline, PipelineAction, PipelineStatus, Project, Stage,
};
use gpui_kit::base::TestSupportExt;
use gpui_kit::{
    AnyElement, App, Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement,
    ListState, ParentElement, Render, Role, SharedString, StatefulInteractiveElement, Styled,
    Subscription, Window, div, prelude::FluentBuilder,
};

use super::{action_notice, color, glyph, name, note};
use crate::repos::RepoScope;
use kernel::calls::{ForgeEdit, PipelineHosts, Scope};
use kernel::forge;
use kernel::resource::{Interest, Resource};
use kernel::ui_state;
use kernel::workspace::Workspace;
use ui::key_hints::HintClick;
use ui::{self, radius, text, theme};

mod item;
mod rows;
mod run;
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
    list_keys: Vec<rows::PipelineListKey>,
    cache: Option<Rc<Vec<rows::CachedPipeline>>>,
    /// The last action's error.
    note: Option<String>,
    busy: bool,
    run: Option<run::RunForm>,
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
        .tooltip(ui::tooltip::for_text(tip))
        .child(glyph(s))
}
