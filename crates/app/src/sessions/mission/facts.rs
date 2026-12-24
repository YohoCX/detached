//! What each repository of the mission stands at: its files, its merge request and its checks.

use std::collections::BTreeMap;

use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::tasks::Goes;
use detached_core::sessions::{MAIN, Workset};
use detached_core::settings::repo_defaults::effective;
use detached_core::types::{Job, MergeRequest, MrState, Pipeline, PipelineStatus, Stage};
use gpui_kit::{App, AppContext, Context, Entity, Global, Subscription, WeakEntity};
use kernel::calls::{MrDetail, PipelineHosts, ScopeId};
use kernel::forge as kforge;
use kernel::repo::Repo;
use kernel::resource::{Interest, Resource};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workset::acceptance;
use kernel::workspace::Workspace;

use super::super::changed::{Changed, ChangedFile};
use super::super::pipeline::{self, Pipe};
use super::next::{At, Checks, Next, Stand, next};

pub(in crate::sessions) struct Facts {
    /// The mission it is about; none for the one on screen.
    mission: Option<String>,
    of: Option<(ScopeId, String)>,
    pub repos: Vec<RepoFacts>,
    rows: Option<(Workset, Interest<Vec<Row>>)>,
    /// How many files the mission changed.
    changed: usize,
    _workspace: Subscription,
}

struct Branch {
    /// The branch, its upstream and its head.
    key: (String, String),
    mr: Interest<Option<MergeRequest>>,
}

struct Runs {
    mr: Option<u64>,
    list: Interest<Vec<Pipeline>>,
}

pub(in crate::sessions) struct RepoFacts {
    pub path: String,
    pub name: String,
    changed: Changed,
    hosts: Interest<PipelineHosts>,
    branch: Option<Branch>,
    /// The merge request this branch had when it was last seen open.
    before: Option<(u64, Interest<MrDetail>)>,
    runs: Option<Runs>,
    jobs: Vec<(Pipeline, Interest<Vec<Stage>>)>,
}

/// One check of a pipeline.
pub(in crate::sessions) struct Check<'a> {
    pub run: &'a Pipeline,
    pub job: &'a Job,
}

fn follow(this: &mut Facts, cx: &mut Context<Facts>) {
    this.follow(cx);
}

fn watch<T: Send + 'static>(resource: Entity<Resource<T>>, cx: &mut Context<Facts>) -> Interest<T> {
    Interest::observe_view(resource, true, follow, cx)
}

fn ready<T: 'static + Send>(interest: &Interest<T>, cx: &App) -> bool {
    interest
        .loaded(cx)
        .is_some_and(|r| r.error.is_none() && r.value.is_some())
}

/// The newest run of each workflow at the newest commit.
fn last_runs(runs: &[Pipeline]) -> Vec<&Pipeline> {
    let newest = runs.iter().max_by_key(|p| (p.created, p.id));
    let mut last: Vec<&Pipeline> = Vec::new();
    for run in runs
        .iter()
        .filter(|p| Some(&p.sha) == newest.map(|n| &n.sha))
    {
        let same =
            |p: &&mut &Pipeline| p.workflow_id == run.workflow_id && p.project == run.project;
        match last.iter_mut().find(same) {
            Some(old) if (run.created, run.id) > (old.created, old.id) => *old = run,
            Some(_) => {}
            None => last.push(run),
        }
    }
    last
}

fn checks_of(runs: &[&Pipeline], jobs: &[Check]) -> Checks {
    let failed = |s: &PipelineStatus| *s == PipelineStatus::Failed;
    let ended = |s: &PipelineStatus| !kforge::active(s);
    if runs.is_empty() {
        Checks::None
    } else if runs.iter().any(|r| failed(&r.status)) {
        let job = jobs
            .iter()
            .find(|c| failed(&c.job.status) && !c.job.allow_failure);
        Checks::Failed(job.map_or_else(|| "A check".into(), |c| c.job.name.clone()))
    } else if runs.iter().any(|r| kforge::active(&r.status)) {
        Checks::Running {
            done: jobs.iter().filter(|c| ended(&c.job.status)).count(),
            total: jobs.len(),
        }
    } else {
        Checks::Passed
    }
}

impl Facts {
    /// Those of the mission on screen, one for every tool that shows them.
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(facts) = shown(cx) {
            return facts;
        }
        let facts = Self::of(None, cx);
        cx.set_global(Shown(facts.downgrade()));
        facts
    }

    pub fn of(mission: Option<String>, cx: &mut App) -> Entity<Self> {
        cx.new(|cx| {
            let mut this = Self {
                mission,
                of: None,
                repos: Vec::new(),
                rows: None,
                changed: 0,
                _workspace: Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
            };
            this.follow(cx);
            this
        })
    }

    fn set<'a>(&self, cx: &'a App) -> Option<&'a Workset> {
        match &self.mission {
            Some(id) => named(id, cx),
            None => set(cx),
        }
    }

    /// The paths and names of its checkouts.
    fn checkouts(&self, cx: &App) -> Vec<(String, String)> {
        let w = Workspace::get(cx);
        if self.mission.is_none() {
            let here = w.session_checkouts();
            return here.map(|r| (r.path.clone(), r.name.clone())).collect();
        }
        let members = self.set(cx).into_iter().flat_map(|set| &set.members);
        members
            .filter(|m| m.state.usable())
            .map(|m| (m.path.clone(), w.name_of(&m.repo).to_owned()))
            .collect()
    }

    fn follow(&mut self, cx: &mut Context<Self>) {
        let w = Workspace::get(cx);
        let id = self.mission.as_deref().unwrap_or(w.session_id()).to_owned();
        let of = (w.scope().id().clone(), id.clone());
        if self.of.as_ref() != Some(&of) {
            self.repos.clear();
            self.rows = None;
            self.of = Some(of);
        }
        let listed = self.checkouts(cx);
        let set = self.set(cx).cloned();
        let mut old = std::mem::take(&mut self.repos);
        for (path, name) in listed {
            let mut repo = match old.iter().position(|r| r.path == path) {
                Some(at) => old.swap_remove(at),
                None => RepoFacts::new(path, cx),
            };
            repo.name = name;
            repo.follow(&id, cx);
            self.repos.push(repo);
        }
        if self.rows.as_ref().map(|(of, _)| of) != set.as_ref() {
            self.rows = set.map(|set| {
                let scope = Workspace::get(cx).scope().clone();
                let rows = acceptance::preview(cx, scope, &set);
                (set, watch(rows, cx))
            });
        }
        let files = |r: &RepoFacts| r.files(cx).map_or(0, |files| files.len());
        let changed = self.repos.iter().map(files).sum();
        let mut moved = std::mem::replace(&mut self.changed, changed) != changed;
        for repo in &self.repos {
            if let Some(at) = repo.pipeline(cx) {
                moved |= pipeline::keep(&repo.path, at, cx);
            }
        }
        if moved {
            cx.refresh_windows();
        }
        cx.notify();
    }

    /// How the mission's checkout `repo` could join its target branch here.
    pub fn row<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Row> {
        let rows = self.rows.as_ref()?.1.loaded(cx)?.value.as_ref()?;
        rows.iter().find(|r| r.checkout == repo)
    }

    /// Whether it is known how the repositories could join here, and which have a merge request.
    pub fn looked(&self, cx: &App) -> bool {
        let asked = |r: &RepoFacts| {
            let branch = r.branch.as_ref();
            r.hosts.loaded(cx).is_some() && branch.is_none_or(|b| b.mr.loaded(cx).is_some())
        };
        let rows = self.rows.as_ref();
        rows.is_some_and(|(_, rows)| rows.loaded(cx).is_some()) && self.repos.iter().all(asked)
    }

    /// Whether all of it goes into local main branches, by the settings of its repositories.
    pub fn goes_to_main(&self, cx: &App) -> bool {
        self.set(cx)
            .is_some_and(|set| set.members.iter().all(|m| goes_to_main(&m.repo, cx)))
    }

    pub fn stands(&self, cx: &App) -> Vec<Stand> {
        let stand = |repo: &RepoFacts| Stand {
            name: repo.name.clone(),
            at: repo.at(self.row(&repo.path, cx), cx),
        };
        self.repos.iter().map(stand).collect()
    }

    pub fn next(&self, cx: &App) -> Option<Next> {
        self.set(cx)?;
        next(&self.stands(cx))
    }

    pub fn refresh(&self, cx: &mut App) {
        for repo in &self.repos {
            repo.refresh(cx);
        }
        if let Some((_, rows)) = &self.rows {
            rows.refresh(cx);
        }
    }
}

/// The mission on screen; none in the plain checkouts.
pub(in crate::sessions) fn set(cx: &App) -> Option<&Workset> {
    named(Workspace::get(cx).session_id(), cx)
}

fn named<'a>(id: &str, cx: &'a App) -> Option<&'a Workset> {
    let mut sets = Workspace::get(cx).sessions().iter();
    sets.find(|set| id != MAIN && set.id == id)
}

/// Whether the work of `repo` joins its main branch without a merge request.
fn goes_to_main(repo: &str, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    let settings = Settings::in_scope(cx, scope);
    settings.is_some_and(|s| effective(s, &scope.workspace, repo).work_goes.value == Goes::Main)
}

struct Shown(WeakEntity<Facts>);

impl Global for Shown {}

fn shown(cx: &App) -> Option<Entity<Facts>> {
    cx.try_global::<Shown>()?.0.upgrade()
}

/// How many files the mission on screen changed.
pub(in crate::sessions) fn changed(cx: &App) -> usize {
    shown(cx).map_or(0, |facts| facts.read(cx).changed)
}

fn seen_key(mission: &str, cx: &App) -> String {
    let scope = Workspace::get(cx).scope().id();
    scope.ui_key("mission.mrs", &[mission])
}

impl RepoFacts {
    fn new(path: String, cx: &mut Context<Facts>) -> Self {
        let scope = Workspace::get(cx).scope().clone();
        let hosts = kforge::pipeline_hosts(cx, scope, &path);
        RepoFacts {
            hosts: watch(hosts, cx),
            name: String::new(),
            changed: Changed::default(),
            branch: None,
            before: None,
            runs: None,
            jobs: Vec::new(),
            path,
        }
    }

    fn follow(&mut self, mission: &str, cx: &mut Context<Facts>) {
        self.changed.follow(&self.path, true, follow, cx);
        let scope = Workspace::get(cx).scope().clone();
        let status = Repo::get(cx, &self.path).and_then(Repo::status);
        let key = status.filter(|_| self.hosted(cx)).and_then(|s| {
            let of = format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?);
            Some((of, s.head.clone().unwrap_or_default()))
        });
        if self.branch.as_ref().map(|b| &b.key) != key.as_ref() {
            self.branch = key.map(|key| Branch {
                mr: watch(
                    kforge::current_mr(cx, scope.clone(), &self.path, &key.0),
                    cx,
                ),
                key,
            });
        }
        self.remember(mission, cx);
        let mr = self.mr(cx).map(|mr| mr.number);
        if self.branch.is_none() {
            self.runs = None;
        } else if self.runs.as_ref().is_none_or(|runs| runs.mr != mr) {
            let list = kforge::pipelines(cx, scope.clone(), &self.path, mr, false);
            self.runs = Some(Runs {
                mr,
                list: watch(list, cx),
            });
        }
        self.follow_jobs(cx);
    }

    fn follow_jobs(&mut self, cx: &mut Context<Facts>) {
        if self
            .runs
            .as_ref()
            .is_some_and(|runs| !ready(&runs.list, cx))
        {
            return;
        }
        let runs: Vec<_> = self.last_runs(cx).into_iter().cloned().collect();
        let known: Vec<_> = self.jobs.iter().map(|(run, _)| run.clone()).collect();
        if runs == known {
            return;
        }
        let ended = known.iter().any(|run| kforge::active(&run.status))
            && !runs.iter().any(|run| kforge::active(&run.status));
        if ended && let Some(branch) = &self.branch {
            branch.mr.refresh(cx);
        }
        let scope = Workspace::get(cx).scope().clone();
        let mut old = std::mem::take(&mut self.jobs);
        for run in runs {
            let jobs = match old.iter().position(|(o, _)| o.id == run.id) {
                Some(at) => {
                    let (_, jobs) = old.swap_remove(at);
                    jobs.refresh(cx);
                    jobs
                }
                None => {
                    let jobs = kforge::jobs(cx, scope.clone(), &self.path, &run.project, run.id);
                    watch(jobs, cx)
                }
            };
            self.jobs.push((run, jobs));
        }
    }

    /// Keeps the number of an open merge request, by which its end is found later.
    fn remember(&mut self, mission: &str, cx: &mut Context<Facts>) {
        if mission == MAIN {
            return;
        }
        let key = seen_key(mission, cx);
        let mut seen: BTreeMap<String, u64> = ui_state::get(&key, cx).unwrap_or_default();
        if let Some(number) = self.mr(cx).map(|mr| mr.number) {
            if seen.insert(self.path.clone(), number) != Some(number) {
                ui_state::set(&key, seen, cx);
            }
            self.before = None;
            return;
        }
        let looked = (self.branch.as_ref()).is_none_or(|branch| ready(&branch.mr, cx));
        let number = seen.get(&self.path).copied();
        if self.hosted(cx) && looked && self.before.as_ref().map(|(n, _)| *n) != number {
            let scope = Workspace::get(cx).scope().clone();
            self.before = number.map(|n| (n, watch(kforge::mr(cx, scope, &self.path, n), cx)));
        }
    }

    pub fn files(&self, cx: &App) -> Option<Vec<ChangedFile>> {
        self.changed.files(&self.path, cx)
    }

    /// Whether there can be a merge request.
    pub fn hosted(&self, cx: &App) -> bool {
        let hosts = self.hosts.loaded(cx).and_then(|r| r.value.as_ref());
        hosts.is_some_and(|h| h.setup.is_none())
    }

    /// Its open merge request.
    pub fn mr<'a>(&self, cx: &'a App) -> Option<&'a MergeRequest> {
        let mr = self.branch.as_ref()?.mr.loaded(cx)?.value.as_ref()?;
        mr.as_ref().filter(|mr| mr.state == MrState::Open)
    }

    fn merged(&self, cx: &App) -> bool {
        let head = Repo::get(cx, &self.path)
            .and_then(Repo::status)
            .and_then(|s| s.head.as_ref());
        self.before
            .as_ref()
            .and_then(|(_, mr)| mr.loaded(cx)?.value.as_ref())
            .is_some_and(|d| d.mr.state == MrState::Merged && Some(&d.mr.head_sha) == head)
    }

    pub fn last_runs<'a>(&self, cx: &'a App) -> Vec<&'a Pipeline> {
        let runs = self.runs.as_ref().and_then(|r| r.list.loaded(cx));
        last_runs(runs.and_then(|r| r.value.as_deref()).unwrap_or_default())
    }

    /// What the pipeline of its merge request is at; None until that is read.
    fn pipeline(&self, cx: &App) -> Option<Pipe> {
        self.hosts.loaded(cx)?.value.as_ref()?;
        let Some(branch) = &self.branch else {
            return Some(Pipe::Calm);
        };
        if !ready(&branch.mr, cx) {
            return None;
        }
        let Some(mr) = self.mr(cx) else {
            return Some(Pipe::Calm);
        };
        let runs = self.runs.as_ref().filter(|r| r.mr == Some(mr.number))?;
        if !ready(&runs.list, cx) {
            return None;
        }
        let last = self.last_runs(cx);
        Some(if last.iter().any(|r| r.status == PipelineStatus::Failed) {
            Pipe::Failed
        } else if last.iter().any(|r| kforge::active(&r.status)) {
            Pipe::Runs(mr.number)
        } else {
            Pipe::Calm
        })
    }

    /// The checks of the last run.
    pub fn checks<'a>(&'a self, cx: &'a App) -> Vec<Check<'a>> {
        let jobs = |run: &'a Pipeline, stages: &'a [Stage]| {
            let jobs = stages.iter().flat_map(|s| &s.jobs);
            jobs.map(move |job| Check { run, job })
        };
        self.jobs
            .iter()
            .filter_map(|(run, stages)| Some(jobs(run, stages.loaded(cx)?.value.as_deref()?)))
            .flatten()
            .collect()
    }

    fn at(&self, row: Option<&Row>, cx: &App) -> At {
        if let Some(mr) = self.mr(cx) {
            let approved = mr.approved_by.len() as u32;
            let said = mr.blocking.as_deref().unwrap_or_default();
            return At::Open {
                checks: match &self.runs {
                    Some(runs) if runs.list.loaded(cx).is_none() => Checks::Unread,
                    _ => checks_of(&self.last_runs(cx), &self.checks(cx)),
                },
                conflict: mr.has_conflicts || said == "conflicts",
                review: mr.approvals_required.is_some_and(|n| approved < n)
                    || said == "not approved"
                    || said == "blocked by branch protection",
                blocked: mr.blocking.clone(),
            };
        }
        if self.merged(cx) {
            return At::Merged;
        }
        if let Some(row) = row
            && matches!(row.merge, Ok(Merge::AlreadyMerged))
        {
            return self.unpushed(row, cx).unwrap_or(At::Merged);
        }
        match self.files(cx).map_or(0, |files| files.len()) {
            0 => At::Unchanged,
            files => At::Changed {
                files,
                hosted: self.hosted(cx) && !row.is_some_and(|row| goes_to_main(&row.repo, cx)),
            },
        }
    }

    fn unpushed(&self, row: &Row, cx: &App) -> Option<At> {
        let target = row.target.as_ref().ok()?;
        let status = Repo::get(cx, &row.repo)?.status()?;
        (status.branch.as_ref() == Some(target) && status.ahead > 0).then(|| At::Unpushed {
            target: target.clone(),
            commits: status.ahead,
        })
    }

    fn refresh(&self, cx: &mut App) {
        if let Some(branch) = &self.branch {
            branch.mr.refresh(cx);
        }
        if let Some(runs) = &self.runs {
            runs.list.refresh(cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use detached_core::types::Project;

    use super::*;

    fn run(id: u64, sha: &str, workflow: Option<u64>, status: PipelineStatus) -> Pipeline {
        Pipeline {
            id,
            workflow_id: workflow,
            project: Project {
                host: "forge.test".into(),
                path: "team/api".into(),
            },
            status,
            ref_: "topic".into(),
            sha: sha.into(),
            source: "push".into(),
            created: id as i64,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        }
    }

    #[test]
    fn the_last_run_is_the_newest_of_each_workflow_at_the_newest_commit() {
        use PipelineStatus::*;
        let runs = [
            run(9, "new", Some(1), Success),
            run(8, "new", Some(2), Running),
            run(7, "new", Some(1), Failed),
            run(5, "old", Some(3), Failed),
        ];
        let last = last_runs(&runs);
        assert_eq!(last.iter().map(|r| r.id).collect::<Vec<_>>(), [9, 8]);
        assert_eq!(
            checks_of(&last, &[]),
            Checks::Running { done: 0, total: 0 },
            "its jobs are not read yet"
        );
        assert_eq!(checks_of(&last[..1], &[]), Checks::Passed);
        assert_eq!(checks_of(&[], &[]), Checks::None);
        assert_eq!(
            checks_of(&[&runs[2]], &[]),
            Checks::Failed("A check".into())
        );
    }
}
