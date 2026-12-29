//! What each repository of the mission stands at: its files, its merge request and its checks.

use std::collections::HashSet;

use detached_core::processes::gate::Status as GateStatus;
use detached_core::said::{Hold, Setup};
use detached_core::sessions::acceptance::{Merge, Row};
use detached_core::sessions::tasks::Goes;
use detached_core::sessions::{MAIN, Workset};
use detached_core::settings::repo_defaults::effective;
use detached_core::types::{
    Job, MergeRequest, MrState, Pipeline, PipelineStatus, RepoStatus, Stage,
};
use gpui_kit::{App, AppContext, Context, Entity, EntityId, Subscription, WeakEntity};
use kernel::calls::{MrDetail, PipelineHosts, ScopeId};
use kernel::forge as kforge;
use kernel::own::{owned, set_own};
use kernel::repo::Repo;
use kernel::resource::{Interest, Known, Resource};
use kernel::settings::Settings;
use kernel::ui_state;
use kernel::workset::acceptance;
use kernel::workspace::Workspace;
use kit::Tone;

use super::super::changed::{Changed, ChangedFile};
use super::super::pipeline::{self, Pipe};
use super::next::{At, Checks, Next, Stand, next};
use crate::forge;
use crate::forge::seen_key;
pub(in crate::sessions) use crate::forge::seen_mrs;

pub(in crate::sessions) struct Facts {
    /// The mission it is about; none for the one on screen.
    mission: Option<String>,
    of: Option<(ScopeId, String)>,
    pub repos: Vec<RepoFacts>,
    rows: Option<(Workset, Interest<Vec<Row>>)>,
    /// How many files the mission changed.
    changed: usize,
    own_badge: Vec<(Tone, String)>,
    seen: bool,
    holders: HashSet<EntityId>,
    _subscriptions: [Subscription; 2],
}

struct Branch {
    /// The branch and its upstream.
    key: String,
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
    Interest::observe_view(resource, false, follow, cx)
}

/// Whether its last load gave a value; None until one ended.
fn ready<T: 'static + Send>(interest: &Interest<T>, cx: &App) -> Option<bool> {
    let r = interest.loaded(cx)?;
    Some(r.error.is_none() && r.value.is_some())
}

fn checks_of(runs: &[&Pipeline], jobs: &[Check]) -> Checks {
    let ended = |s: &PipelineStatus| !kforge::active(s);
    let failed = || {
        jobs.iter()
            .find(|c| c.job.status == PipelineStatus::Failed && !c.job.allow_failure)
    };
    match kforge::worst(runs).map(|r| &r.status) {
        None | Some(PipelineStatus::Skipped) => Checks::None,
        Some(PipelineStatus::Failed) => {
            Checks::Failed(failed().map_or_else(|| "A check".into(), |c| c.job.name.clone()))
        }
        Some(PipelineStatus::Running | PipelineStatus::Pending) => match failed() {
            Some(job) => Checks::Failed(job.job.name.clone()),
            None => Checks::Running {
                done: jobs.iter().filter(|c| ended(&c.job.status)).count(),
                total: jobs.len(),
            },
        },
        Some(status @ (PipelineStatus::Cancelled | PipelineStatus::Manual)) => {
            Checks::Stopped(status.clone())
        }
        Some(PipelineStatus::Success) => Checks::Passed,
    }
}

impl Facts {
    /// Those of the mission on screen, one for every tool that shows them.
    pub fn shared(cx: &mut App) -> Entity<Self> {
        if let Some(facts) = shown(cx) {
            return facts;
        }
        let facts = Self::of(None, cx);
        set_own(facts.downgrade(), cx);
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
                own_badge: Vec::new(),
                seen: true,
                holders: HashSet::new(),
                _subscriptions: [
                    Workspace::observe(cx, |this: &mut Self, cx| this.follow(cx)),
                    acceptance::observe_all(cx, |this: &mut Self, cx| this.follow(cx)),
                ],
            };
            this.follow(cx);
            this
        })
    }

    pub fn hold_by(&mut self, id: EntityId, seen: bool, cx: &mut Context<Self>) {
        match seen {
            true => self.holders.insert(id),
            false => self.holders.remove(&id),
        };
        self.set_seen(!self.holders.is_empty(), cx);
    }

    pub fn set_seen(&mut self, seen: bool, cx: &mut Context<Self>) {
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        if seen {
            self.follow(cx);
        }
        if let Some((_, rows)) = &mut self.rows {
            rows.hold(seen, cx);
        }
        let all = self.mission.is_some();
        for repo in &mut self.repos {
            repo.hold(seen, all, cx);
        }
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
        if !self.seen {
            if self.mission.is_none() && self.of.as_ref() == Some(&of) {
                let files = |r: &RepoFacts| r.files(cx).map_or(0, |files| files.len());
                let changed = self.repos.iter().map(files).sum();
                let own = super::super::checks::own_badges(cx);
                let mut moved = std::mem::replace(&mut self.changed, changed) != changed;
                if self.own_badge != own {
                    self.own_badge = own;
                    moved = true;
                }
                if moved {
                    cx.refresh_windows();
                }
            }
            return;
        }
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
        if self.mission.is_none() {
            let own = super::super::checks::own_badges(cx);
            if self.own_badge != own {
                self.own_badge = own;
                moved = true;
            }
        }
        for repo in &self.repos {
            if let Some(at) = repo.pipeline(cx) {
                moved |= pipeline::keep(&repo.path, at, cx);
            }
        }
        let preview = self.rows.as_ref().and_then(|(set, _)| {
            let rows = acceptance::loaded_preview(cx, set)?;
            Some((set.clone(), super::super::state::verdict_of(rows)))
        });
        if let Some((set, at)) = preview {
            moved |= super::super::state::keep_preview(&set, at, cx);
        }
        if moved {
            cx.refresh_windows();
        }
        cx.notify();
    }

    /// Those of the checkouts `paths` that are still in the mission.
    pub fn repos_at(&self, paths: &[String]) -> Vec<&RepoFacts> {
        let at = |path: &String| self.repos.iter().find(|r| r.path == *path);
        paths.iter().filter_map(at).collect()
    }

    /// How the mission's checkout `repo` could join its target branch here.
    pub fn row<'a>(&self, repo: &str, cx: &'a App) -> Option<&'a Row> {
        let rows = self.rows.as_ref()?.1.loaded(cx)?.value.as_ref()?;
        rows.iter().find(|r| r.checkout == repo)
    }

    /// Whether the acceptance preview is still loading, failed, or loaded.
    pub fn rows_known<'a>(&self, cx: &'a App) -> Known<'a, [Row]> {
        match &self.rows {
            Some((_, rows)) => match rows.known(cx) {
                Known::Reading => Known::Reading,
                Known::Failed(why) => Known::Failed(why),
                Known::Is(list, why) => Known::Is(list.as_slice(), why),
            },
            None => Known::Is(&[], None),
        }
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

    pub fn stands(&self, cx: &App) -> Vec<Stand> {
        let w = Workspace::get(cx);
        let session = self.mission.as_deref().unwrap_or(w.session_id());
        let run = acceptance::peek(cx, w.scope().id(), session);
        let stand = |repo: &RepoFacts| {
            let checking = run.is_some_and(|run| run.is_checking(&repo.path));
            Stand {
                name: repo.name.clone(),
                at: repo.at(self.row(&repo.path, cx), checking, cx),
            }
        };
        self.repos.iter().map(stand).collect()
    }

    /// How many commits of the work wait to be pushed.
    pub fn unpushed(&self, cx: &App) -> u32 {
        let commits = self.stands(cx).into_iter().map(|s| match s.at {
            At::Unpushed { commits, .. } | At::Ahead { commits } => commits,
            _ => 0,
        });
        commits.sum()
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
pub(super) fn goes_to_main(repo: &str, cx: &App) -> bool {
    let scope = Workspace::get(cx).scope().id();
    let settings = Settings::in_scope(cx, scope);
    settings.is_some_and(|s| effective(s, &scope.workspace, repo).work_goes.value == Goes::Main)
}

fn shown(cx: &App) -> Option<Entity<Facts>> {
    owned::<WeakEntity<Facts>>(cx)?.upgrade()
}

/// How many files the mission on screen changed.
pub(in crate::sessions) fn changed(cx: &App) -> usize {
    shown(cx).map_or(0, |facts| facts.read(cx).changed)
}

/// Whether it was merged with the checkout's last commit.
pub(in crate::sessions) fn took(mr: &MrDetail, status: &RepoStatus) -> bool {
    mr.mr.state == MrState::Merged && Some(&mr.mr.head_sha) == status.head.as_ref()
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
        self.changed.follow(&self.path, true, false, follow, cx);
        let scope = Workspace::get(cx).scope().clone();
        let status = Repo::get(cx, &self.path).and_then(Repo::status);
        let key = status
            .filter(|_| self.hosted(cx))
            .and_then(|s| Some(format!("{}\0{}", s.branch.as_ref()?, s.upstream.as_ref()?)));
        if self.branch.as_ref().map(|b| &b.key) != key.as_ref() {
            self.branch = key.map(|key| Branch {
                mr: watch(kforge::current_mr(cx, scope.clone(), &self.path, &key), cx),
                key,
            });
            (self.runs, self.jobs) = (None, Vec::new());
        }
        self.remember(mission, cx);
        match &self.branch {
            None => (self.runs, self.jobs) = (None, Vec::new()),
            Some(branch) => {
                if let Some(mr) = branch.mr.loaded(cx) {
                    if mr.error.is_some() {
                        if mr.value.is_none() {
                            (self.runs, self.jobs) = (None, Vec::new());
                        }
                    } else if let Some(mr) = mr.value.as_ref() {
                        let of = mr
                            .as_ref()
                            .filter(|mr| mr.state == MrState::Open)
                            .map(|mr| mr.number);
                        if self.runs.as_ref().is_none_or(|runs| runs.mr != of) {
                            let list =
                                kforge::pipelines(cx, scope.clone(), &self.path, of, false, None);
                            self.runs = Some(Runs {
                                mr: of,
                                list: watch(list, cx),
                            });
                        }
                    }
                }
            }
        }
        self.follow_jobs(cx);
    }

    fn follow_jobs(&mut self, cx: &mut Context<Facts>) {
        if self
            .runs
            .as_ref()
            .is_some_and(|r| ready(&r.list, cx) != Some(true))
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
            let active = kforge::active(&run.status);
            let jobs = match old.iter().position(|(o, _)| o.id == run.id) {
                Some(at) => {
                    let (was, jobs) = old.swap_remove(at);
                    if was.status != run.status {
                        kforge::jobs(cx, scope.clone(), &self.path, &run.project, run.id, active);
                        jobs.refresh(cx);
                    }
                    jobs
                }
                None => watch(
                    kforge::jobs(cx, scope.clone(), &self.path, &run.project, run.id, active),
                    cx,
                ),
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
        let mut seen = seen_mrs(mission, cx);
        if let Some(number) = self.mr(cx).map(|mr| mr.number) {
            if seen.insert(self.path.clone(), number) != Some(number) {
                ui_state::set(&key, seen, cx);
            }
            self.before = None;
            return;
        }
        let looked =
            (self.branch.as_ref()).is_none_or(|branch| ready(&branch.mr, cx) == Some(true));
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

    /// Whether its server did not say when it was last asked for the merge request.
    fn unread(&self, cx: &App) -> bool {
        let mr = self.branch.as_ref().and_then(|b| b.mr.known(cx).error());
        mr.is_some() || matches!(self.hosts.known(cx), Known::Failed(_))
    }

    /// Its open merge request.
    pub fn mr<'a>(&self, cx: &'a App) -> Option<&'a MergeRequest> {
        let mr = self.branch.as_ref()?.mr.loaded(cx)?.value.as_ref()?;
        mr.as_ref().filter(|mr| mr.state == MrState::Open)
    }

    fn merged(&self, cx: &App) -> bool {
        let status = Repo::get(cx, &self.path).and_then(Repo::status);
        let mr = (self.before.as_ref()).and_then(|(_, mr)| mr.loaded(cx)?.value.as_ref());
        mr.zip(status).is_some_and(|(mr, status)| took(mr, status))
    }

    pub fn last_runs<'a>(&self, cx: &'a App) -> Vec<&'a Pipeline> {
        let runs = self.runs.as_ref().and_then(|r| r.list.loaded(cx));
        kforge::last_runs(runs.and_then(|r| r.value.as_deref()).unwrap_or_default())
    }

    fn jobs_known<'a>(&self, cx: &'a App) -> Known<'a, ()> {
        self.jobs.iter().fold(Known::Is(&(), None), |acc, (_, j)| {
            match (acc, j.known(cx)) {
                (Known::Reading, _) | (_, Known::Reading) => Known::Reading,
                (Known::Failed(why), _) | (_, Known::Failed(why)) => Known::Failed(why),
                (Known::Is(_, a), Known::Is(_, b)) => Known::Is(&(), a.or(b)),
            }
        })
    }

    pub fn jobs_loaded(&self, cx: &App) -> bool {
        !self.jobs.is_empty() && matches!(self.jobs_known(cx), Known::Is(..))
    }

    /// What is known of the runs of its branch, or what keeps them from being read.
    pub fn runs_known<'a>(&self, cx: &'a App) -> Result<Known<'a, ()>, Setup> {
        let hosts = self.hosts.known(cx);
        if let Known::Is(h, _) = &hosts
            && let Some(setup) = &h.setup
        {
            return Err(setup.clone());
        }
        let Some(branch) = &self.branch else {
            let status = Repo::get(cx, &self.path).and_then(|r| r.status.as_ref());
            return Ok(match (hosts, status) {
                (Known::Failed(why), _) => Known::Failed(why),
                (_, Some(Err(why))) => Known::Failed(why),
                (Known::Reading, _) | (_, None) => Known::Reading,
                _ => Known::Is(&(), None),
            });
        };
        let Some(runs) = &self.runs else {
            return Ok(match branch.mr.known(cx) {
                Known::Failed(why) => Known::Failed(why),
                _ => Known::Reading,
            });
        };
        Ok(
            match (
                branch.mr.known(cx),
                runs.list.known(cx),
                self.jobs_known(cx),
            ) {
                (Known::Reading, ..) | (_, Known::Reading, _) | (.., Known::Reading) => {
                    Known::Reading
                }
                (_, Known::Failed(why), _) | (.., Known::Failed(why)) => Known::Failed(why),
                (mr, Known::Is(_, why), Known::Is(_, jobs_why)) => {
                    Known::Is(&(), why.or(jobs_why).or(mr.error()))
                }
            },
        )
    }

    fn ahead(&self, cx: &App) -> u32 {
        Repo::get(cx, &self.path)
            .and_then(Repo::status)
            .filter(|s| s.upstream.is_some() && !s.upstream_gone)
            .map_or(0, |s| s.ahead)
    }

    fn head_matches(&self, mr: &MergeRequest, cx: &App) -> bool {
        let head = Repo::get(cx, &self.path)
            .and_then(Repo::status)
            .and_then(|s| s.head.as_deref());
        head.is_some_and(|head| head == mr.head_sha)
    }

    /// What the pipeline of its merge request is at; None until that is read.
    fn pipeline(&self, cx: &App) -> Option<Pipe> {
        if self.hosts.loaded(cx)?.value.is_none() {
            return Some(Pipe::Unknown);
        }
        let Some(branch) = &self.branch else {
            return Some(Pipe::Calm);
        };
        if !ready(&branch.mr, cx)? {
            return Some(Pipe::Unknown);
        }
        let Some(mr) = self.mr(cx) else {
            return Some(Pipe::Calm);
        };
        if self.ahead(cx) > 0 || !self.head_matches(mr, cx) {
            return None;
        }
        let runs = self.runs.as_ref().filter(|r| r.mr == Some(mr.number))?;
        if !ready(&runs.list, cx)? || matches!(self.jobs_known(cx), Known::Failed(_)) {
            return Some(Pipe::Unknown);
        }
        Some(
            match kforge::worst(&self.last_runs(cx)).map(|r| &r.status) {
                Some(PipelineStatus::Failed) => Pipe::Failed,
                Some(PipelineStatus::Running | PipelineStatus::Pending) => Pipe::Runs(mr.number),
                Some(PipelineStatus::Cancelled | PipelineStatus::Manual) => Pipe::Stopped,
                Some(PipelineStatus::Success | PipelineStatus::Skipped) | None => Pipe::Calm,
            },
        )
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

    fn at(&self, row: Option<&Row>, checking: bool, cx: &App) -> At {
        let gate_failed =
            !checking && row.is_some_and(|r| matches!(r.gate, Ok(GateStatus::Failed(_))));
        if let Some(mr) = self.mr(cx) {
            let commits = self.ahead(cx);
            if commits > 0 {
                return At::Ahead { commits };
            }
            let approved = mr.approved_by.len() as u32;
            let held = mr.blocking.as_ref();
            let current = self.head_matches(mr, cx);
            let mut checks = match (
                self.runs.as_ref().map(|runs| runs.list.known(cx)),
                self.jobs_known(cx),
            ) {
                _ if !current => Checks::Unread,
                (Some(Known::Reading), _) => Checks::Unread,
                (Some(Known::Failed(_)), _) | (_, Known::Failed(_)) => Checks::Unknown,
                (_, jobs) => match checks_of(&self.last_runs(cx), &self.checks(cx)) {
                    Checks::Failed(ref name) if name == "A check" && jobs.error().is_some() => {
                        Checks::Unknown
                    }
                    other => other,
                },
            };
            if gate_failed && !matches!(checks, Checks::Failed(_)) {
                checks = Checks::Failed("Repository's check".into());
            }
            return At::Open {
                checks,
                conflict: current && (mr.has_conflicts || matches!(held, Some(Hold::Conflicts(_)))),
                review: mr.approvals_required.is_some_and(|n| approved < n)
                    || matches!(held, Some(Hold::Unapproved(_)))
                    || approved == 0 && matches!(held, Some(Hold::Protected(_))),
                blocked: held.map(|why| forge::held(why).into()),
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
        let nothing = row.is_some_and(|row| row.merge == Ok(Merge::NoCommits));
        let to_main = row.is_some_and(|row| goes_to_main(&row.repo, cx));
        match self.files(cx).map_or(0, |files| files.len()) {
            0 if !nothing && row.is_some_and(|row| row.merged) => At::Merged,
            0 if self.files(cx).is_none() && self.changed.error(cx).is_some() => At::Uncompared,
            0 => At::Unchanged,
            _ if gate_failed => At::CheckFailed {
                hosted: self.hosted(cx) && !to_main,
            },
            _ if self.unread(cx) && !to_main => At::Unread,
            files => At::Changed {
                files,
                hosted: self.hosted(cx) && !to_main,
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
        if Repo::get(cx, &self.path).is_some_and(|r| matches!(r.status, Some(Err(_)))) {
            let scope = Workspace::get(cx).scope().id().clone();
            kernel::invalidate::status_in(cx, &scope, &self.path).detach();
        }
        self.hosts.refresh(cx);
        if let Some(branch) = &self.branch {
            branch.mr.refresh(cx);
        }
        if let Some(runs) = &self.runs {
            runs.list.refresh(cx);
        }
        for (_, jobs) in &self.jobs {
            jobs.refresh(cx);
        }
    }

    fn hold(&mut self, seen: bool, all: bool, cx: &mut App) {
        if all {
            self.changed.hold(seen, cx);
        }
        self.hosts.hold(seen, cx);
        if let Some(branch) = &mut self.branch {
            branch.mr.hold(seen, cx);
        }
        if let Some((_, before)) = &mut self.before {
            before.hold(seen, cx);
        }
        if let Some(runs) = &mut self.runs {
            runs.list.hold(seen, cx);
        }
        for (_, jobs) in &mut self.jobs {
            jobs.hold(seen, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use detached_core::types::Project;

    use super::*;

    fn run(status: PipelineStatus) -> Pipeline {
        Pipeline {
            id: 1,
            workflow_id: None,
            project: Project {
                host: "forge.test".into(),
                path: "team/api".into(),
            },
            status,
            ref_: "topic".into(),
            sha: "new".into(),
            source: "push".into(),
            created: 1,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        }
    }

    #[test]
    fn checks_are_told_by_the_worst_of_the_last_runs() {
        use PipelineStatus::*;
        let (passed, runs, failed) = (run(Success), run(Running), run(Failed));
        assert_eq!(
            checks_of(&[&passed, &runs], &[]),
            Checks::Running { done: 0, total: 0 },
            "its jobs are not read yet"
        );
        assert_eq!(checks_of(&[&passed], &[]), Checks::Passed);
        assert_eq!(checks_of(&[], &[]), Checks::None);
        assert_eq!(
            checks_of(&[&runs, &failed], &[]),
            Checks::Failed("A check".into())
        );
    }

    #[test]
    fn cancelled_manual_and_skipped_checks_are_not_passed() {
        use PipelineStatus::*;
        let (passed, cancelled, manual, skipped) =
            (run(Success), run(Cancelled), run(Manual), run(Skipped));
        assert_eq!(checks_of(&[&cancelled], &[]), Checks::Stopped(Cancelled));
        assert_eq!(checks_of(&[&manual], &[]), Checks::Stopped(Manual));
        assert_eq!(
            checks_of(&[&passed, &cancelled], &[]),
            Checks::Stopped(Cancelled)
        );
        assert_eq!(checks_of(&[&passed, &manual], &[]), Checks::Stopped(Manual));
        assert_eq!(checks_of(&[&skipped], &[]), Checks::None);
    }
}
