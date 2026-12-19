//! Defined processes: each repo's definitions as a resource, and the runs started, each with its
//! state, readiness and the end of its log, already redacted by core.

use std::collections::{HashMap, HashSet, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use detached_core::backend::{self, Answer, Mode, Reply, Tool};
use detached_core::error::{Error, Result};
use detached_core::host::{Act, DefineAct, Op, ProcAct};
use detached_core::processes::scripts::{self, Candidate};
use detached_core::processes::{self, Agents, Definition, Entry, Output, Run, gate};
use detached_core::state::AppState;
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, AppContext, AsyncApp, Context, Entity, Global, Subscription, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Level};
use crate::blocking::{self, FRAME};
use crate::calls::{Scope, ScopeId};
use crate::host::Identity;
use crate::resource::{self, On, Policy, Resource};
use crate::session::{Answer as Decision, Item, Session};
use crate::workspace::Workspace;

/// The `kind` of the ask that an agent's `define` shows.
pub const DEFINE: &str = "define";

/// The lines of a run's log kept.
pub const LOG: usize = 2000;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum State {
    /// Not started yet.
    Stopped,
    Starting,
    Running,
    /// Its code, None after a signal.
    Exited(Option<i32>),
    Failed(String),
}

pub struct Proc {
    pub repo: String,
    pub name: String,
    pub state: State,
    pub ready: bool,
    pub ready_line: Option<String>,
    pub log: VecDeque<String>,
    workspace: String,
    log_revision: u64,
    mirrored_running: Option<bool>,
    run: Option<Run>,
    /// Bumped by each stop: a start or restart from before one does not run.
    stops: u64,
    /// Spawns and stops under way.
    busy: u32,
    /// Stops waiting until none is.
    idle: Vec<oneshot::Sender<()>>,
    /// Takes the run's output; a new start drops the last run's.
    _drain: Option<Task<()>>,
}

impl Proc {
    fn new(repo: String, name: String) -> Self {
        Self {
            repo,
            name,
            state: State::Stopped,
            ready: false,
            ready_line: None,
            log: VecDeque::new(),
            workspace: String::new(),
            log_revision: 0,
            mirrored_running: None,
            run: None,
            stops: 0,
            busy: 0,
            idle: vec![],
            _drain: None,
        }
    }

    /// Started and not stopped: its exit may not have come in yet.
    pub fn running(&self) -> bool {
        self.mirrored_running
            .unwrap_or_else(|| self.run.is_some() || self.state == State::Starting)
    }

    fn done(&mut self) {
        self.busy -= 1;
        if self.busy == 0 {
            self.idle.drain(..).for_each(|s| _ = s.send(()));
        }
    }

    fn on(&mut self, batch: Vec<Output>, cx: &mut Context<Self>) {
        let mut status = false;
        let mut logged = false;
        for o in batch {
            match o {
                Output::Line(l) => {
                    logged = true;
                    self.log_revision += 1;
                    if self.log.len() == LOG {
                        self.log.pop_front();
                    }
                    self.log.push_back(l);
                }
                Output::Ready => {
                    status = true;
                    self.ready = true;
                    self.ready_line = self.log.back().cloned();
                }
                Output::Exit(code) => {
                    status = true;
                    self.state = State::Exited(code);
                    self.run = None;
                }
            }
        }
        if status {
            changed(cx);
        } else if logged {
            notify_host(cx);
            cx.notify();
        }
    }
}

#[derive(Default)]
struct Procs {
    local: Vec<Entity<Proc>>,
    mirrors: HashMap<ScopeId, Vec<Entity<Proc>>>,
    deleting: HashSet<(String, String)>,
    closing: Arc<AtomicBool>,
}

impl Global for Procs {}

#[derive(Default)]
struct HostProcs;

impl Global for HostProcs {}

fn notify_host(cx: &mut App) {
    if cx.has_global::<HostProcs>() {
        cx.global_mut::<HostProcs>();
    }
}

fn changed(cx: &mut Context<Proc>) {
    cx.global_mut::<Procs>();
    notify_host(cx);
    cx.notify();
}

pub fn init(cx: &mut App) {
    cx.default_global::<Procs>();
    cx.on_app_quit(|cx| {
        let local = cx
            .try_global::<Procs>()
            .map(|procs| {
                procs.closing.store(true, Ordering::Release);
                procs.local.clone()
            })
            .unwrap_or_default();
        let runs: Vec<Run> = local
            .into_iter()
            .filter_map(|p| {
                p.update(cx, |p, _| {
                    p.stops += 1;
                    p._drain = None;
                    p.run.take()
                })
            })
            .collect();
        let (done, wait) = oneshot::channel();
        if !runs.is_empty() {
            let _ = std::thread::Builder::new()
                .name("process shutdown".into())
                .spawn(move || {
                    std::thread::scope(|s| {
                        for run in runs {
                            s.spawn(move || run.stop());
                        }
                    });
                    let _ = done.send(());
                });
        }
        async move {
            let _ = wait.await;
        }
    })
    .detach();
}

pub(crate) fn observe_host(cx: &mut App, mut wake: impl FnMut() + 'static) -> Subscription {
    cx.default_global::<HostProcs>();
    cx.observe_global::<HostProcs>(move |_| wake())
}

pub fn observe_runs<V: 'static>(cx: &mut Context<V>) -> Subscription {
    cx.observe_global::<Procs>(|_, cx| cx.notify())
}

pub fn observe_all<V: 'static>(
    cx: &mut Context<V>,
    mut on_change: impl FnMut(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.observe_global::<Procs>(move |this, cx| on_change(this, cx))
}

/// `repo`'s definitions.
pub fn definitions(cx: &mut App, repo: &str) -> Entity<Resource<Vec<Entry>>> {
    let scope = Scope::local(Workspace::get(cx).local_id().workspace.clone());
    definitions_in(cx, scope, repo)
}

pub fn definitions_in(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Vec<Entry>>> {
    let repo = repo.to_owned();
    resource::named_for_view(
        cx,
        scope,
        format!("processes:{repo}"),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![
            On::Status(repo.clone()),
            On::ProcessDefinitions(repo.clone()),
        ],
        move |scope, cx| scope.process_definitions(cx, repo.clone()),
    )
}

pub fn check_scripts(cx: &mut App, scope: Scope, repo: &str) -> Entity<Resource<Vec<Candidate>>> {
    let repo = repo.to_owned();
    resource::named_for_view(
        cx,
        scope,
        format!("check-scripts:{repo}"),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![On::Status(repo.clone())],
        move |scope, cx| scope.check_scripts(cx, repo.clone()),
    )
}

/// A local run, including when the active workspace is remote.
pub fn get(cx: &App, repo: &str, name: &str) -> Option<Entity<Proc>> {
    get_in(cx, Workspace::get(cx).local_id(), repo, name)
}

pub fn get_in(cx: &App, scope: &ScopeId, repo: &str, name: &str) -> Option<Entity<Proc>> {
    runs_in(cx, scope, repo).find(|p| p.read(cx).name == name)
}

pub(crate) struct LocalRun {
    pub pid: u32,
    pub workspace: String,
    pub repo: String,
    pub name: String,
    pub ready: bool,
}

pub(crate) fn running_local(cx: &App) -> Vec<LocalRun> {
    let Some(procs) = cx.try_global::<Procs>() else {
        return vec![];
    };
    procs
        .local
        .iter()
        .filter_map(|p| {
            let p = p.read(cx);
            let pid = p.run.as_ref()?.pid();
            (pid > 0).then(|| LocalRun {
                pid,
                workspace: p.workspace.clone(),
                repo: p.repo.clone(),
                name: p.name.clone(),
                ready: p.ready,
            })
        })
        .collect()
}

pub fn all_in<'a>(cx: &'a App, scope: &ScopeId) -> &'a [Entity<Proc>] {
    match cx.try_global::<Procs>() {
        Some(procs) if scope.is_local() => &procs.local,
        Some(procs) => procs.mirrors.get(scope).map_or(&[], Vec::as_slice),
        None => &[],
    }
}

pub fn runs_in<'a>(
    cx: &'a App,
    scope: &ScopeId,
    repo: &'a str,
) -> impl Iterator<Item = Entity<Proc>> + 'a {
    all_in(cx, scope)
        .iter()
        .filter(move |p| p.read(cx).repo == repo)
        .cloned()
}

fn entity(cx: &mut App, repo: &str, name: &str) -> Entity<Proc> {
    get(cx, repo, name).unwrap_or_else(|| {
        let p = cx.new(|_| Proc::new(repo.into(), name.into()));
        cx.default_global::<Procs>().local.push(p.clone());
        notify_host(cx);
        p
    })
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct RunView {
    repo: String,
    name: String,
    state: State,
    running: bool,
    ready: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    ready_line: Option<String>,
    log_revision: u64,
}

fn paths<'a>(scope: &'a ScopeId, w: &'a Workspace) -> impl Iterator<Item = &'a str> {
    w.repos_in(scope)
        .iter()
        .map(|r| r.path.as_str())
        .chain(
            w.sessions_in(scope)
                .iter()
                .flat_map(|s| s.members.iter().map(|m| m.path.as_str())),
        )
        .map(move |path| w.path_key_in(scope, path))
}

pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Vec<RunView> {
    let w = Workspace::get(cx);
    let paths: HashSet<_> = paths(scope, w).collect();
    all_in(cx, scope)
        .iter()
        .map(|p| p.read(cx))
        .filter(|p| paths.contains(w.path_key_in(scope, &p.repo)))
        .map(|p| RunView {
            repo: p.repo.clone(),
            name: p.name.clone(),
            state: p.state.clone(),
            running: p.running(),
            ready: p.ready,
            ready_line: p.ready_line.clone(),
            log_revision: p.log_revision,
        })
        .collect()
}

pub(crate) fn project(scope: &ScopeId, views: Vec<RunView>, cx: &mut App) {
    let mut previous: HashMap<_, _> = all_in(cx, scope)
        .iter()
        .map(|p| {
            let run = p.read(cx);
            ((run.repo.clone(), run.name.clone()), p.clone())
        })
        .collect();
    let mut runs = Vec::with_capacity(views.len());
    let mut added = false;
    let mut any_status = false;
    for view in views {
        let key = (view.repo, view.name);
        let p = previous.remove(&key).unwrap_or_else(|| {
            added = true;
            cx.new(|_| Proc::new(key.0.clone(), key.1.clone()))
        });
        let run = p.read(cx);
        let log_changed = run.log_revision != view.log_revision;
        let status_changed = run.state != view.state
            || run.ready != view.ready
            || run.ready_line != view.ready_line
            || run.mirrored_running != Some(view.running);
        if log_changed || status_changed {
            any_status |= status_changed;
            p.update(cx, |run, cx| {
                run.state = view.state;
                run.ready = view.ready;
                run.ready_line = view.ready_line;
                run.mirrored_running = Some(view.running);
                run.log_revision = view.log_revision;
                cx.notify();
            });
        }
        runs.push(p);
        if log_changed {
            refresh_log(scope, &key.0, &key.1, cx);
        }
    }
    if added || !previous.is_empty() {
        cx.default_global::<Procs>()
            .mirrors
            .insert(scope.clone(), runs);
        for ((repo, name), p) in previous {
            p.update(cx, |run, cx| {
                if run.mirrored_running != Some(false) {
                    run.mirrored_running = Some(false);
                    cx.notify();
                }
            });
            refresh_log(scope, &repo, &name, cx);
        }
    } else if any_status {
        let _ = cx.default_global::<Procs>();
    }
}

fn log_key(repo: &str, name: &str) -> String {
    format!("process-log:{repo}:{name}")
}

fn refresh_log(scope: &ScopeId, repo: &str, name: &str, cx: &mut App) {
    if let Some(resource) = resource::find_named::<Vec<String>>(cx, scope, &log_key(repo, name)) {
        resource.update(cx, |log, cx| log.refresh(cx));
    }
}

pub fn log_in(cx: &mut App, scope: Scope, repo: &str, name: &str) -> Entity<Resource<Vec<String>>> {
    let key = log_key(repo, name);
    let (repo, name) = (repo.to_owned(), name.to_owned());
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![],
        move |scope, cx| scope.process_log(cx, repo.clone(), name.clone()),
    )
}

pub(crate) fn log_tail(cx: &App, scope: &ScopeId, repo: &str, name: &str) -> Vec<String> {
    let w = Workspace::get(cx);
    let path = w.path_key_in(scope, repo);
    let Some(run) = get(cx, repo, name).filter(|_| paths(scope, w).any(|p| p == path)) else {
        return vec![];
    };
    // JSON escaping can expand each byte sixfold.
    let mut left: usize = 4 * 1024 * 1024;
    let mut tail: Vec<_> = run
        .read(cx)
        .log
        .iter()
        .rev()
        .map_while(|line| {
            left = left.checked_sub(line.len() + 1)?;
            Some(line.clone())
        })
        .collect();
    tail.reverse();
    tail
}

#[derive(Serialize, Deserialize)]
pub enum Edit {
    Create { name: String, def: Definition },
    Save { name: String, def: Definition },
    CreateCheck(Candidate),
    Delete(String),
    Control { name: String, op: Op },
}

pub(crate) fn edit(cx: &mut App, scope: &ScopeId, repo: String, edit: Edit) -> Task<Result<()>> {
    let core = crate::core(cx).clone();
    let work = match edit {
        Edit::Control { name, op } => {
            return match op {
                Op::Start => start_with(cx, Some(&scope.workspace), &repo, &name, false, false),
                Op::Stop => stop(cx, &repo, &name, false),
                Op::Restart => restart_with(cx, Some(&scope.workspace), &repo, &name, false, false),
            };
        }
        Edit::Create { name, mut def } => {
            def.name = name;
            let repo = repo.clone();
            blocking::run(cx, move || processes::create(&core, Path::new(&repo), &def))
        }
        Edit::Save { name, mut def } => {
            def.name = name;
            let repo = repo.clone();
            blocking::run(cx, move || processes::save(&core, Path::new(&repo), &def))
        }
        Edit::CreateCheck(candidate) => {
            let repo = repo.clone();
            blocking::run(cx, move || {
                scripts::create_check(&core, Path::new(&repo), candidate)
            })
        }
        Edit::Delete(name) => {
            let key = (repo.clone(), name.clone());
            if !cx.default_global::<Procs>().deleting.insert(key.clone()) {
                return Task::ready(Err(Error::Other(format!("{name} is being deleted."))));
            }
            let stopped = get(cx, &repo, &name).map(|p| halt(cx, p));
            let scope = scope.clone();
            return detached(
                cx,
                || Err(crate::app_closed()),
                async move |cx| {
                    if let Some(stopped) = stopped {
                        stopped.await;
                    }
                    let (repo_rm, name_rm) = (repo.clone(), name.clone());
                    let done = cx.update(|cx| {
                        blocking::run(cx, move || {
                            processes::remove(&core, Path::new(&repo_rm), &name_rm)
                        })
                    });
                    let result = done.await;
                    cx.update(|cx| {
                        let gone = result.is_ok().then(|| get(cx, &key.0, &key.1)).flatten();
                        let procs = cx.global_mut::<Procs>();
                        procs.deleting.remove(&key);
                        if let Some(p) = gone {
                            procs.local.retain(|e| e != &p);
                        }
                        notify_host(cx);
                        crate::invalidate::process_definitions_changed(cx, &scope, &repo);
                    });
                    result
                },
            );
        }
    };
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = work.await;
            cx.update(|cx| crate::invalidate::process_definitions_changed(cx, &scope, &repo));
            result
        },
    )
}

/// Whether `name`'s definition lets agents start, stop and restart it.
fn allowed(cx: &App, repo: &str, name: &str) -> Task<Result<()>> {
    let (core, repo, name) = (crate::core(cx).clone(), repo.to_string(), name.to_string());
    blocking::run(cx, move || {
        granted(&processes::get(&core, Path::new(&repo), &name)?)
    })
}

fn granted(def: &processes::Definition) -> Result<()> {
    match def.agents {
        Agents::Start => Ok(()),
        _ => Err(Error::Other(format!(
            "The definition of {} does not let agents start, stop or restart it.",
            def.name
        ))),
    }
}

/// Starts `name` of `repo` from its definition; `agent` first checks that it lets agents. A stop
/// meanwhile cancels it, and a run that is stopping refuses it.
pub fn start(cx: &mut App, repo: &str, name: &str, agent: bool) -> Task<Result<()>> {
    start_with(cx, None, repo, name, agent, false)
}

fn start_with(
    cx: &mut App,
    workspace: Option<&str>,
    repo: &str,
    name: &str,
    agent: bool,
    local_git: bool,
) -> Task<Result<()>> {
    let p = entity(cx, repo, name);
    let ws = workspace
        .map(str::to_owned)
        .unwrap_or_else(|| Workspace::get(cx).local_id().workspace.clone());
    p.update(cx, |p, _| p.workspace = ws);
    let since = p.read(cx).stops;
    if !agent {
        return run(cx, &p, since, false, local_git, repo, name);
    }
    let check = allowed(cx, repo, name);
    let (repo, name) = (repo.to_string(), name.to_string());
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            check.await?;
            cx.update(|cx| run(cx, &p, since, true, local_git, &repo, &name))
                .await
        },
    )
}

/// Stops the run of `name` and what it started, and cancels any start or restart under way;
/// resolves once they ended.
pub fn stop(cx: &mut App, repo: &str, name: &str, agent: bool) -> Task<Result<()>> {
    let p = get(cx, repo, name);
    if !agent {
        return match p {
            Some(p) => {
                let done = halt(cx, p);
                cx.spawn(async move |_| {
                    done.await;
                    Ok(())
                })
            }
            None => Task::ready(Ok(())),
        };
    }
    let check = allowed(cx, repo, name);
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            check.await?;
            if let Some(p) = p {
                cx.update(|cx| halt(cx, p)).await;
            }
            Ok(())
        },
    )
}

/// Stops the run and starts it again, unless a stop comes meanwhile.
pub fn restart(cx: &mut App, repo: &str, name: &str, agent: bool) -> Task<Result<()>> {
    restart_with(cx, None, repo, name, agent, false)
}

fn restart_with(
    cx: &mut App,
    workspace: Option<&str>,
    repo: &str,
    name: &str,
    agent: bool,
    local_git: bool,
) -> Task<Result<()>> {
    let p = entity(cx, repo, name);
    let ws = workspace
        .map(str::to_owned)
        .unwrap_or_else(|| Workspace::get(cx).local_id().workspace.clone());
    p.update(cx, |p, _| p.workspace = ws);
    let since = p.read(cx).stops;
    let check = agent.then(|| allowed(cx, repo, name));
    let (repo, name) = (repo.to_string(), name.to_string());
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            if let Some(check) = check {
                check.await?;
            }
            if p.read_with(cx, |p, _| p.stops) != since {
                return Err(stopped(&name));
            }
            let mine = cx.update(|cx| halt(cx, p.clone())).await;
            cx.update(|cx| run(cx, &p, mine, agent, local_git, &repo, &name))
                .await
        },
    )
}

fn stopped(name: &str) -> Error {
    Error::Other(format!("{name} was stopped meanwhile."))
}

/// Runs `f` detached so dropping the caller's `Task` cannot skip cleanup.
fn detached<R: 'static>(
    cx: &App,
    or: impl FnOnce() -> R + 'static,
    f: impl AsyncFnOnce(&mut AsyncApp) -> R + 'static,
) -> Task<R> {
    let (tx, rx) = oneshot::channel();
    crate::spawn(cx, async move |cx| {
        let _ = tx.send(f(cx).await);
    })
    .detach();
    cx.spawn(async move |_| rx.await.unwrap_or_else(|_| or()))
}

/// Spawns the run, unless a stop came since `since` or a run is still there or stopping. For an
/// `agent` the definition it launches must still let agents.
fn run(
    cx: &mut App,
    p: &Entity<Proc>,
    since: u64,
    agent: bool,
    local_git: bool,
    repo: &str,
    name: &str,
) -> Task<Result<()>> {
    let (closing, deleting) = cx.try_global::<Procs>().map_or_else(
        || (Arc::new(AtomicBool::new(false)), false),
        |procs| {
            (
                procs.closing.clone(),
                procs.deleting.contains(&(repo.into(), name.into())),
            )
        },
    );
    let refused = match p.read(cx) {
        _ if closing.load(Ordering::Acquire) => Some(crate::app_closed()),
        p if p.stops != since => Some(stopped(name)),
        _ if deleting => Some(Error::Other(format!("{name} is being deleted."))),
        p if p.busy > 0 || p.running() => {
            Some(Error::Other(format!("{name} is running or stopping.")))
        }
        _ => None,
    };
    if let Some(e) = refused {
        return Task::ready(Err(e));
    }
    p.update(cx, |p, cx| {
        (p.state, p.ready, p.ready_line) = (State::Starting, false, None);
        p.busy += 1;
        p.log.clear();
        p.log_revision += 1;
        changed(cx);
    });
    let (core, repo, name) = (crate::core(cx).clone(), repo.to_string(), name.to_string());
    let queue = Arc::new(Mutex::new(Queue::default()));
    let (wake, mut woken) = mpsc::unbounded::<()>();
    let sink = queue.clone();
    let closing_bg = closing.clone();
    let started = blocking::run(cx, move || {
        let def = processes::get(&core, Path::new(&repo), &name)?;
        if agent {
            granted(&def)?;
        }
        let output = move |o| {
            if sink.lock().unwrap().push(o) {
                _ = wake.unbounded_send(());
            }
        };
        let run = if local_git {
            processes::start_local(&core, Path::new(&repo), &def, output)
        } else {
            processes::start(&core, Path::new(&repo), &def, output)
        }?;
        if closing_bg.load(Ordering::Acquire) {
            run.stop();
            return Err(crate::app_closed());
        }
        Ok(run)
    });
    let p = p.clone();
    detached(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let run = started.await;
            p.update(cx, |p, cx| {
                changed(cx);
                p.done();
                let run = run.inspect_err(|e| p.state = State::Failed(e.to_string()))?;
                if closing.load(Ordering::Acquire) {
                    p.state = State::Stopped;
                    let _ = std::thread::Builder::new()
                        .name("process shutdown".into())
                        .spawn(move || run.stop());
                    return Err(crate::app_closed());
                }
                (p.state, p.run) = (State::Running, Some(run));
                p._drain = Some(crate::spawn_entity(cx, async move |p, cx| {
                    while woken.next().await.is_some() {
                        let batch = queue.lock().unwrap().take();
                        if p.update(cx, |p, cx| p.on(batch, cx)).is_err() {
                            return;
                        }
                        cx.background_executor().timer(FRAME).await;
                    }
                }));
                Ok(())
            })
        },
    )
}

/// Cancels the starts under way, waits for the spawns and stops in progress, then stops the run,
/// which stays in place until it ended; resolves with the stop count it set.
fn halt(cx: &mut App, p: Entity<Proc>) -> Task<u64> {
    let (stops, busy) = p.update(cx, |p, _| {
        p.stops += 1;
        let busy = (p.busy > 0).then(|| {
            let (tx, rx) = oneshot::channel();
            p.idle.push(tx);
            rx
        });
        (p.stops, busy)
    });
    detached(
        cx,
        move || stops,
        async move |cx| {
            if let Some(idle) = busy {
                _ = idle.await;
            }
            let stopper = p.update(cx, |p, _| {
                let stopper = p.run.as_ref().map(Run::stopper);
                p.busy += stopper.is_some() as u32;
                stopper
            });
            if let Some(stopper) = stopper {
                cx.update(|cx| blocking::run(cx, move || stopper.stop()))
                    .await;
                p.update(cx, |p, cx| {
                    p.run = None;
                    p.done();
                    changed(cx);
                });
            }
            stops
        },
    )
}

/// What a run printed since the last frame took it; past `LOG` lines the oldest go.
#[derive(Default)]
struct Queue {
    items: VecDeque<Output>,
    lines: usize,
    dropped: usize,
}

impl Queue {
    /// Whether it was empty, so the drain needs waking.
    fn push(&mut self, o: Output) -> bool {
        let woke = self.items.is_empty() && self.dropped == 0;
        self.lines += matches!(o, Output::Line(_)) as usize;
        self.items.push_back(o);
        if self.lines > LOG {
            let first = self.items.iter().position(|o| matches!(o, Output::Line(_)));
            first.map(|i| self.items.remove(i));
            (self.lines, self.dropped) = (self.lines - 1, self.dropped + 1);
        }
        woke
    }

    fn take(&mut self) -> Vec<Output> {
        let dropped = std::mem::take(&mut self.dropped);
        let mark = (dropped > 0).then(|| Output::Line(format!("… {dropped} lines dropped")));
        self.lines = 0;
        mark.into_iter().chain(self.items.drain(..)).collect()
    }
}

/// An agent's `proc` action as `who`, on a repo of the workspace it reads: what it did, also in
/// Events.
pub fn act(cx: &mut App, who: &Identity, act: &ProcAct) -> Task<Result<String>> {
    let scope = who.scope(cx);
    act_in(cx, &scope, who, None, &mut act.clone())
}

pub(crate) fn act_in(
    cx: &mut App,
    scope: &ScopeId,
    who: &Identity,
    defaults: Option<&[String]>,
    act: &mut ProcAct,
) -> Task<Result<String>> {
    let repo = match who.resolve_repo(scope, defaults, act.repo.as_deref(), cx) {
        Ok(r) if r.read_only => {
            return Task::ready(Err(Error::Other(format!(
                "{} is a read-only knowledge base repository.",
                r.name
            ))));
        }
        Ok(r) => r,
        Err(e) => return Task::ready(Err(Error::Other(e))),
    };
    act.repo = Some(repo.path.clone());
    let name = act.name.as_str();
    let local_git = who.can.contains(&"report_step");
    let (done, verb) = match act.op {
        Op::Start => (
            start_with(
                cx,
                Some(&scope.workspace),
                &repo.path,
                name,
                true,
                local_git,
            ),
            "started",
        ),
        Op::Stop => (stop(cx, &repo.path, name, true), "stopped"),
        Op::Restart => (
            restart_with(
                cx,
                Some(&scope.workspace),
                &repo.path,
                name,
                true,
                local_git,
            ),
            "restarted",
        ),
    };
    let said = format!("An agent {verb} the process {name} in {}.", repo.name);
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            done.await?;
            let event = said.clone();
            cx.update(|cx| {
                Activity::global(cx).update(cx, |a, cx| a.record(Level::Warn, event, cx))
            });
            Ok(said)
        },
    )
}

/// An agent's `define`. A brand-new definition without a profile goes by the chat's mode; changing
/// one, a profile or the gate wait for the owner in every mode; one out of agents' reach is refused.
pub(crate) fn define(
    cx: &mut App,
    who: &Identity,
    me: Entity<Session>,
    mut act: DefineAct,
) -> Task<std::result::Result<String, String>> {
    let (scope, defaults, at) = {
        let s = me.read(cx);
        (s.workspace().clone(), s.repos(cx), s.turn_at())
    };
    let resolved = match who.resolve_repo(&scope, Some(&defaults), act.repo.as_deref(), cx) {
        Ok(r) if r.read_only => {
            return Task::ready(Err(format!(
                "{} is a read-only knowledge base repository.",
                r.name
            )));
        }
        Ok(r) => r,
        Err(e) => return Task::ready(Err(e)),
    };
    let (repo_path, shown) = (resolved.path, resolved.name);
    act.repo = Some(repo_path.clone());
    let def = Definition {
        name: act.name.clone(),
        command: act.command.clone(),
        folder: act.folder.clone().unwrap_or_default(),
        profile: act.profile.clone(),
        ready: act.ready.clone(),
        agents: Agents::Start,
    };
    if let Err(e) = processes::check(&def) {
        return Task::ready(Err(e.to_string()));
    }
    let core = crate::core(cx).clone();
    let (repo, name) = (repo_path.clone(), act.name.clone());
    let was = blocking::run(cx, move || existing(&core, &repo, &name));
    crate::spawn_or(
        cx,
        || Err("The definition request ended.".into()),
        async move |cx| {
            let was = was.await.map_err(|e| e.to_string())?;
            let name = def.name.clone();
            if let Some(access) = was
                && access != Agents::Start
            {
                return Err(format!(
                    "{name} in {repo_path} has {access:?} access. Its owner keeps it out of agents' reach."
                ));
            }
            let free = was.is_none() && def.profile.is_none() && name != gate::NAME;
            let card = backend::random();
            let tool = Tool {
                id: card.clone(),
                kind: Some(DEFINE.into()),
                title: Some(format!("Define the process {name} in {shown}")),
                input: Some(serde_json::json!(act)),
                ..Default::default()
            };
            let (said, answer) = oneshot::channel();
            let reply = Reply::new(move |a| _ = said.send((a, detached_core::os::now())));
            let mode = cx.update(|cx| {
                me.update(cx, |s, cx| {
                    match (s.same_turn(at), free) {
                        (false, _) => {}
                        (true, true) => s.ask_action(tool, None, reply, cx),
                        (true, false) => s.ask_user(tool, None, reply, cx),
                    }
                    s.option("mode").and_then(Mode::parse).map(Mode::label)
                })
            });
            let (answer, when) = answer.await.map_err(|_| "The definition request ended.")?;
            let mut result = match answer {
                Answer::Allow if cx.update(|cx| me.read(cx).same_turn(at)) => {
                    let saved = cx.update(|cx| {
                        let (core, repo) = (crate::core(cx).clone(), repo_path.clone());
                        blocking::run(cx, move || save_definition(&core, &repo, &def, was))
                    });
                    saved
                        .await
                        .map_err(|e| format!("Could not save the definition: {e}"))
                }
                Answer::Reject => Err("Declined by the user.".into()),
                _ => Err("The turn ended before the process was defined.".into()),
            };
            cx.update(|cx| {
                if result.is_ok() {
                    crate::invalidate::process_definitions_changed(cx, &scope, &repo_path);
                }
                me.update(cx, |s, cx| {
                    let ask = s
                        .items
                        .iter_mut()
                        .rev()
                        .find(|item| matches!(item, Item::Ask { tool, .. } if tool.id == card));
                    if let Some(Item::Ask { tool, answer, .. }) = ask {
                        let message = match &mut result {
                            Ok(message) | Err(message) => message,
                        };
                        let outcome = if *answer == Decision::Rejected {
                            "No definition written."
                        } else {
                            message.as_str()
                        };
                        tool.output = Some(serde_json::json!({
                            "at": when, "mode": mode, "result": outcome,
                        }));
                        let source = match answer {
                            Decision::Auto => mode,
                            Decision::Once | Decision::Always | Decision::Rejected => Some("owner"),
                            _ => None,
                        };
                        if let Some(source) = source {
                            message.push_str(&format!(
                                " Decision recorded at {when} (Unix seconds, {source})."
                            ));
                        }
                    }
                    if result.is_ok() {
                        s.acted(Act::Define(act), cx);
                    } else {
                        cx.notify();
                    }
                });
            });
            result
        },
    )
}

fn save_definition(
    core: &AppState,
    repo: &str,
    def: &Definition,
    was: Option<Agents>,
) -> Result<String> {
    if existing(core, repo, &def.name)? != was {
        return Err(Error::Other(format!("{} changed meanwhile.", def.name)));
    }
    if was.is_none() {
        processes::create(core, Path::new(repo), def)?;
    } else {
        processes::save(core, Path::new(repo), def)?;
    }
    let status = match processes::entry(core, Path::new(repo), &def.name) {
        Ok(Some(e)) if !e.item.trusted => "Awaiting acceptance in Sharing.".into(),
        Ok(Some(e)) => match e.def {
            Ok(read) if read != *def => {
                "The definition changed before its saved contents could be verified.".into()
            }
            Ok(_) if e.item.scope == detached_core::store::Scope::Local => {
                "Local definition accepted automatically.".into()
            }
            Ok(_) => "Shared definition accepted in Sharing.".into(),
            Err(why) => format!("Accepted in Sharing. Could not load the definition: {why}"),
        },
        Ok(None) => "Could not verify the saved definition in Sharing.".into(),
        Err(why) => format!("Could not verify Sharing status: {why}"),
    };
    Ok(format!(
        "Saved the process {} in {repo}. {status}",
        def.name
    ))
}

/// What agents may do with `name`'s definition, `None` when there is none.
fn existing(core: &AppState, repo: &str, name: &str) -> Result<Option<Agents>> {
    processes::entry(core, Path::new(repo), name)?
        .map(|e| {
            e.def
                .map(|d| d.agents)
                .map_err(|e| Error::Other(format!("{name}: {e}")))
        })
        .transpose()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[gpui::test]
    fn the_host_process_keeps_its_run_and_log_through_a_dropped_subscription(
        cx: &mut gpui::TestAppContext,
    ) {
        use std::cell::Cell;
        use std::rc::Rc;
        use std::sync::Arc;

        use detached_core::git::testutil::Sandbox;

        use crate::calls::{Pipe, serve_local};
        use crate::remote::{LinkState, Remote};
        use crate::resource::Interest;

        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let checkout = sb.clone_pair("repo");
        let repo = checkout.display().to_string();
        let (workspace, _) =
            detached_core::api::add_folder_in(&sb.state, None, repo.clone()).unwrap();
        host.update(|cx| crate::init(Arc::new(sb.state), cx));
        let next_feed = Rc::new(Cell::new(true));
        let (tx, mut pipes) = mpsc::unbounded();
        let remote = host.read(|server| {
            let calls = Scope::loopback("home".into(), workspace.clone(), server);
            let next_feed = next_feed.clone();
            cx.update(|cx| {
                Remote::connect(
                    "home".into(),
                    workspace,
                    move || {
                        let calls = calls.clone();
                        let tx = tx.clone();
                        let feed = next_feed.replace(false);
                        async move {
                            if feed {
                                let (client, host) = Pipe::pair();
                                tx.unbounded_send(host).unwrap();
                                Ok(client)
                            } else {
                                calls.open().await
                            }
                        }
                    },
                    cx,
                )
            })
        });
        let exec = cx.foreground_executor().clone();
        let pipe = exec.block_test(pipes.next()).unwrap();
        let feed = host.update(|cx| serve_local(cx, pipe));
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let local = cx.update(|cx| entity(cx, &repo, "web"));
        let (defs, log) = cx.update(|cx| {
            let defs = definitions_in(cx, scope.clone(), &repo);
            let log = log_in(cx, scope.clone(), &repo, "web");
            (Interest::new(defs, cx), Interest::new(log, cx))
        });
        let write = |cx: &mut gpui::TestAppContext, edit| {
            exec.block_test(cx.update(|cx| scope.edit_process(cx, repo.clone(), edit)))
        };
        let control = |op| Edit::Control {
            name: "web".into(),
            op,
        };
        crate::wait_until(cx, |cx| {
            defs.read(cx).value.as_ref().is_some_and(Vec::is_empty)
        });
        let def = Definition {
            name: "web".into(),
            command: concat!(
                "echo up; while [ ! -f resume ]; do sleep 0.1; done; ",
                "echo resumed; exec sleep 60"
            )
            .into(),
            ready: Some("^up$".into()),
            ..Default::default()
        };
        write(
            cx,
            Edit::Save {
                name: def.name.clone(),
                def: def.clone(),
            },
        )
        .unwrap();
        crate::wait_until(cx, |cx| {
            defs.read(cx)
                .value
                .as_ref()
                .is_some_and(|entries| entries.iter().any(|e| e.def.as_ref() == Ok(&def)))
        });
        write(cx, control(Op::Start)).unwrap();
        crate::wait_until(cx, |cx| {
            get_in(cx, scope.id(), &repo, "web").is_some_and(|p| p.read(cx).ready)
                && log
                    .read(cx)
                    .value
                    .as_deref()
                    .is_some_and(|lines| lines == ["up"])
        });
        let mirror = cx.read(|cx| get_in(cx, scope.id(), &repo, "web").unwrap());
        assert_ne!(mirror, local);
        let duplicate = Edit::Create {
            name: def.name.clone(),
            def: Definition {
                command: "echo duplicate".into(),
                ..Default::default()
            },
        };
        assert!(matches!(write(cx, duplicate), Err(Error::ProcessExists(name)) if name == "web"));
        assert_eq!(
            host.read(|cx| processes::get(crate::core(cx), &checkout, "web").unwrap()),
            def
        );
        let pid = host.read(|cx| {
            get(cx, &repo, "web")
                .unwrap()
                .read(cx)
                .run
                .as_ref()
                .unwrap()
                .pid()
        });

        cx.run_until_parked();
        next_feed.set(true);
        drop(feed);
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Reconnecting);
        assert!(write(cx, control(Op::Stop)).is_err());
        std::fs::write(checkout.join("resume"), "").unwrap();
        crate::wait_until(&mut host, |cx| {
            get(cx, &repo, "web").is_some_and(|run| {
                run.read(cx)
                    .log
                    .back()
                    .is_some_and(|line| line == "resumed")
            })
        });
        cx.read(|cx| assert_eq!(log.read(cx).value.as_deref().unwrap(), ["up"]));
        cx.executor().advance_clock(Duration::from_secs(1));
        let pipe = exec.block_test(pipes.next()).unwrap();
        let _feed = host.update(|cx| serve_local(cx, pipe));
        crate::wait_until(cx, |cx| {
            remote.read(cx).state() == &LinkState::Online
                && log
                    .read(cx)
                    .value
                    .as_deref()
                    .is_some_and(|lines| lines == ["up", "resumed"])
        });
        cx.read(|cx| {
            let current = get_in(cx, scope.id(), &repo, "web").unwrap();
            assert_eq!(current, mirror);
            assert_eq!(current.read(cx).state, State::Running);
            assert!(current.read(cx).running() && current.read(cx).ready);
            assert!(!local.read(cx).running());
        });
        host.read(|cx| {
            let run = get(cx, &repo, "web").unwrap();
            assert_eq!(run.read(cx).run.as_ref().unwrap().pid(), pid);
        });

        std::fs::remove_file(checkout.join("resume")).unwrap();
        write(cx, control(Op::Restart)).unwrap();
        crate::wait_until(cx, |cx| {
            mirror.read(cx).running()
                && mirror.read(cx).ready
                && log
                    .read(cx)
                    .value
                    .as_deref()
                    .is_some_and(|lines| lines == ["up"])
        });
        write(cx, Edit::Delete("web".into())).unwrap();
        crate::wait_until(cx, |cx| {
            !mirror.read(cx).running() && defs.read(cx).value.as_ref().is_some_and(Vec::is_empty)
        });
    }

    /// The kernel on a repo with `slow`, which runs `command` and lets agents start it.
    #[cfg(unix)]
    fn slow(cx: &mut gpui::TestAppContext, command: &str) -> (tempfile::TempDir, String) {
        let dir = crate::boot(cx);
        let core = cx.update(|cx| crate::core(cx).clone());
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut init = std::process::Command::new("git");
        let init = init.args(["init", "-q"]).current_dir(&repo).status();
        assert!(init.unwrap().success());
        let repo = repo.display().to_string();
        let def = processes::Definition {
            name: "slow".into(),
            command: command.into(),
            agents: Agents::Start,
            ..Default::default()
        };
        processes::save(&core, Path::new(&repo), &def).unwrap();
        cx.executor().allow_parking();
        (dir, repo)
    }

    /// A string only this run's processes of one test hold: pgrep sees every process on the
    /// machine, other runs of the test and what they left included.
    #[cfg(unix)]
    fn marker(test: &str) -> String {
        format!("{test}-{}", std::process::id())
    }

    /// Whether a process holding `marker` runs. Only its absence is sure: a process that is
    /// just starting may not show its arguments yet.
    #[cfg(unix)]
    fn alive(marker: &str) -> bool {
        let out = std::process::Command::new("pgrep")
            .args(["-f", marker])
            .output();
        !out.unwrap().stdout.is_empty()
    }

    /// The run's process group.
    #[cfg(unix)]
    fn group(cx: &mut gpui::TestAppContext, repo: &str) -> Option<u32> {
        let p = cx.update(|cx| get(cx, repo, "slow").unwrap());
        p.read_with(cx, |p, _| p.run.as_ref().map(|r| r.pid()))
    }

    #[cfg(unix)]
    fn in_group(group: u32) -> bool {
        let mut kill = std::process::Command::new("kill");
        // Without `--`, procps' kill reports success for `-0 -<pgid>` of a group that is gone.
        let kill = kill.args(["-0", "--", &format!("-{group}")]);
        kill.stderr(std::process::Stdio::null())
            .status()
            .unwrap()
            .success()
    }

    #[cfg(unix)]
    fn done<R: 'static>(cx: &mut gpui::TestAppContext, t: Task<R>) -> R {
        cx.foreground_executor().block_test(t)
    }

    #[cfg(unix)]
    fn running(cx: &mut gpui::TestAppContext, repo: &str) -> bool {
        let p = cx.update(|cx| get(cx, repo, "slow").unwrap());
        p.read_with(cx, |p, _| p.running())
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_stop_while_it_starts_ends_the_run(cx: &mut gpui::TestAppContext) {
        let marker = &marker("stop-while-starting");
        let (_dir, repo) = slow(cx, &format!("sleep 30; echo {marker}"));
        for restart in [false, true] {
            let started = cx.update(|cx| start(cx, &repo, "slow", false));
            let stopped = cx.update(|cx| match restart {
                false => stop(cx, &repo, "slow", false),
                true => super::restart(cx, &repo, "slow", false),
            });
            done(cx, stopped).unwrap();
            let _ = done(cx, started);
            if restart {
                let group = group(cx, &repo).expect("the restart's own run");
                assert!(in_group(group));
                let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
                done(cx, stopped).unwrap();
            }
            assert!(!alive(marker), "restart: {restart}");
            assert!(!running(cx, &repo));
        }
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_stop_cancels_a_restart_under_way_or_waiting_for_its_check(cx: &mut gpui::TestAppContext) {
        let marker = &marker("restart-then-stop");
        let (_dir, repo) = slow(cx, &format!("echo up; sleep 30; echo {marker}"));
        for agent in [false, true] {
            let started = cx.update(|cx| start(cx, &repo, "slow", false));
            done(cx, started).unwrap();
            let group = group(cx, &repo).unwrap();
            assert!(in_group(group));
            let restarted = cx.update(|cx| restart(cx, &repo, "slow", agent));
            let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
            done(cx, stopped).unwrap();
            assert!(done(cx, restarted).is_err(), "agent: {agent}");
            assert!(!in_group(group) && !alive(marker), "agent: {agent}");
            assert!(!running(cx, &repo));
        }
    }

    #[cfg(unix)]
    #[gpui::test]
    fn a_start_is_refused_while_a_stop_waits_for_the_run_to_end(cx: &mut gpui::TestAppContext) {
        let marker = &marker("slow-to-stop");
        let command =
            format!("trap 'sleep 1; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done");
        let (_dir, repo) = slow(cx, &command);
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        // Its trap is set once it printed.
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
        });
        let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
        cx.run_until_parked();
        assert!(running(cx, &repo), "the handle stays while it stops");
        let again = cx.update(|cx| start(cx, &repo, "slow", false));
        let refused = done(cx, again).unwrap_err().to_string();
        assert!(refused.contains("running or stopping"), "{refused}");
        done(cx, stopped).unwrap();
        assert!(!alive(marker) && !running(cx, &repo));
        let again = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, again).unwrap();
        let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
        done(cx, stopped).unwrap();
    }

    #[cfg(unix)]
    #[gpui::test]
    fn an_agent_s_restart_does_not_launch_once_its_grant_is_revoked(cx: &mut gpui::TestAppContext) {
        let marker = &marker("revoked-restart");
        let command =
            format!("trap 'sleep 1; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done");
        let (_dir, repo) = slow(cx, &command);
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
        });
        let restarted = cx.update(|cx| restart(cx, &repo, "slow", true));
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)
        });
        let core = cx.update(|cx| crate::core(cx).clone());
        let mut def = processes::get(&core, Path::new(&repo), "slow").unwrap();
        def.agents = Agents::Read;
        processes::save(&core, Path::new(&repo), &def).unwrap();
        let refused = done(cx, restarted).unwrap_err().to_string();
        assert!(refused.contains("does not let agents"), "{refused}");
        assert!(!alive(marker) && !running(cx, &repo));
    }

    #[test]
    fn the_queue_keeps_the_last_lines_and_says_how_many_went() {
        let mut q = Queue::default();
        let line = |i: usize| Output::Line(format!("line {i}"));
        assert!(q.push(line(0)));
        assert!(!(1..3 * LOG).any(|i| q.push(line(i))));
        q.push(Output::Exit(Some(0)));
        let got = q.take();
        assert_eq!(got.len(), LOG + 2);
        assert_eq!(got[0], Output::Line(format!("… {} lines dropped", 2 * LOG)));
        assert_eq!(got[1], line(2 * LOG));
        assert_eq!(got[LOG + 1], Output::Exit(Some(0)));
        assert!(q.push(line(0)));
        assert_eq!(q.take(), [line(0)]);
    }

    #[cfg(unix)]
    #[gpui::test]
    fn quit_stops_running_defined_processes(cx: &mut gpui::TestAppContext) {
        let marker = &marker("quit-stops-proc");
        let command = format!("trap '' HUP; echo {marker}; exec sleep 30");
        let (_dir, repo) = slow(cx, &command);
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
        });
        let pgid = group(cx, &repo).unwrap();
        assert!(in_group(pgid));

        cx.update(|cx| cx.shutdown());
        assert!(!in_group(pgid) && !alive(marker));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn delete_removes_the_run_from_memory(cx: &mut gpui::TestAppContext) {
        let marker = &marker("delete-frees-proc");
        let (_dir, repo) = slow(cx, &format!("echo {marker}; exec sleep 30"));
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
        });
        let weak = cx.read(|cx| get(cx, &repo, "slow").unwrap().downgrade());
        let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
        let deleted = cx.update(|cx| edit(cx, &scope, repo.clone(), Edit::Delete("slow".into())));
        done(cx, deleted).unwrap();
        assert!(cx.read(|cx| get(cx, &repo, "slow").is_none()));
        assert!(weak.upgrade().is_none());
        assert!(!alive(marker));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn dropped_start_stop_and_delete_tasks_never_wedge(cx: &mut gpui::TestAppContext) {
        let marker = &marker("dropped-tasks");
        let command =
            format!("trap 'sleep 0.3; exit 0' TERM; echo {marker}; while :; do sleep 0.1; done");
        let (_dir, repo) = slow(cx, &command);

        // Drop start mid-spawn: busy clears and the run reaches Running.
        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        assert!(cx.read(|cx| get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)));
        drop(started);
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| {
                let p = p.read(cx);
                p.busy == 0 && p.state == State::Running && p.log.iter().any(|l| l == marker)
            })
        });

        // Drop stop mid-stop: busy clears and a later start succeeds.
        let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).busy > 0)
        });
        drop(stopped);
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| {
                let p = p.read(cx);
                p.busy == 0 && !p.running()
            })
        });
        assert!(!alive(marker));

        let restarted = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, restarted).unwrap();
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).log.iter().any(|l| l == marker))
        });

        // Drop delete mid-stop: deleting clears, process stops, and the run leaves memory.
        let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
        let deleted = cx.update(|cx| edit(cx, &scope, repo.clone(), Edit::Delete("slow".into())));
        let key = (repo.clone(), "slow".to_string());
        assert!(cx.read(|cx| cx.global::<Procs>().deleting.contains(&key)));
        drop(deleted);
        crate::wait_until(cx, |cx| {
            !cx.global::<Procs>().deleting.contains(&key) && get(cx, &repo, "slow").is_none()
        });
        assert!(!alive(marker));
        let core = cx.read(|cx| crate::core(cx).clone());
        assert!(
            processes::entry(&core, Path::new(&repo), "slow")
                .unwrap()
                .is_none()
        );
    }

    #[cfg(unix)]
    #[gpui::test]
    fn log_lines_notify_proc_without_waking_procs_global(cx: &mut gpui::TestAppContext) {
        use std::cell::Cell;
        use std::rc::Rc;

        let command = concat!(
            "echo up; while [ ! -f go ]; do sleep 0.05; done; ",
            "for i in 1 2 3 4 5; do echo line-$i; done; ",
            "while :; do sleep 0.1; done"
        );
        let (dir, repo) = slow(cx, command);
        let core = cx.read(|cx| crate::core(cx).clone());
        let mut def = processes::get(&core, Path::new(&repo), "slow").unwrap();
        def.ready = Some("^up$".into());
        processes::save(&core, Path::new(&repo), &def).unwrap();

        let started = cx.update(|cx| start(cx, &repo, "slow", false));
        done(cx, started).unwrap();
        crate::wait_until(cx, |cx| {
            get(cx, &repo, "slow").is_some_and(|p| p.read(cx).ready)
        });

        let proc = cx.read(|cx| get(cx, &repo, "slow").unwrap());
        let global_hits = Rc::new(Cell::new(0usize));
        let entity_hits = Rc::new(Cell::new(0usize));
        let gh = global_hits.clone();
        let eh = entity_hits.clone();
        let _subs = cx.update(|cx| {
            (
                cx.observe_global::<Procs>(move |_| gh.set(gh.get() + 1)),
                cx.observe(&proc, move |_, _| eh.set(eh.get() + 1)),
            )
        });
        cx.run_until_parked();
        global_hits.set(0);
        entity_hits.set(0);

        std::fs::write(dir.path().join("repo/go"), "").unwrap();
        crate::wait_until(cx, |cx| proc.read(cx).log.iter().any(|l| l == "line-5"));
        assert!(entity_hits.get() >= 1);
        assert_eq!(global_hits.get(), 0);

        let stopped = cx.update(|cx| stop(cx, &repo, "slow", false));
        done(cx, stopped).unwrap();
        assert!(global_hits.get() >= 1);
    }
}
