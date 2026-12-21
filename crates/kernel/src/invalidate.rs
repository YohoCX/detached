//! The one place that decides what is stale: a job's end or a write, the rescan, window activation,
//! time and the watcher.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::mem;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::api;
use detached_core::settings::FileProblem;
use detached_core::types::RepoInfo;
use detached_core::watch::{Batch, Watcher};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{
    App, AppContext, BorrowAppContext, Context, Entity, EntityId, Global, Subscription, Task,
};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Level, Notice, OpEnded};
use crate::blocking;
use crate::calls::ScopeId;
use crate::repo::Repo;
use crate::resource::{self, Input, On};
use crate::waiting;
use crate::workspace::{ProjectionChanged, Workspace, pick};

struct Visible(bool);

impl Global for Visible {}

type StatusKey = (ScopeId, String);

/// The repos whose status loads, their queued waiters and monotonic order per repo key.
#[derive(Default)]
struct Loading {
    waiters: HashMap<StatusKey, Vec<oneshot::Sender<()>>>,
    seq: u64,
    latest: HashMap<StatusKey, u64>,
}

impl Global for Loading {}

pub(crate) fn bump_status(cx: &mut App, scope: &ScopeId, path: &str) -> u64 {
    let loading = cx.default_global::<Loading>();
    loading.seq += 1;
    let seq = loading.seq;
    loading.latest.insert((scope.clone(), path.into()), seq);
    seq
}

pub(crate) fn accept_status(cx: &mut App, scope: &ScopeId, path: &str, seq: u64) -> bool {
    let latest = &mut cx.default_global::<Loading>().latest;
    let key = (scope.clone(), path.into());
    if latest.get(&key).is_some_and(|&cur| cur > seq) {
        return false;
    }
    latest.insert(key, seq);
    true
}

/// How many times the window lost focus, and whether it is away now.
#[derive(Default)]
struct Away(u64, bool);

impl Global for Away {}

/// Each repo's `Away` count when its last status load began with the window active.
#[derive(Default)]
struct Loaded(HashMap<StatusKey, u64>);

impl Global for Loaded {}

#[derive(Default)]
struct Rescan {
    running: bool,
    again: bool,
    /// The next pass loads every status, not only those loaded before the window went away.
    all: bool,
    /// Bumped by each list a settings change applies, so a listing begun before it is dropped.
    listed: u64,
}

impl Global for Rescan {}

pub(crate) fn init(cx: &mut App) {
    cx.subscribe(&Activity::global(cx), |_, e: &OpEnded, cx| {
        (!e.repo.is_empty()).then(|| status_in(cx, &e.scope, &e.repo).detach());
    })
    .detach();
}

/// Invalidates a local checkout after a local write.
pub fn status(cx: &mut App, repo: &str) -> Task<()> {
    let scope = Workspace::get(cx).local_id().clone();
    status_in(cx, &scope, repo)
}

/// Whether a status read is pending for this checkout in the active workspace.
pub fn status_loading(cx: &App, repo: &str) -> bool {
    let w = Workspace::get(cx);
    cx.try_global::<Loading>().is_some_and(|loading| {
        !loading.waiters.is_empty()
            && loading
                .waiters
                .contains_key(&(w.scope().id().clone(), w.path_key(repo).into()))
    })
}

fn notify_status(key: &StatusKey, cx: &mut App) {
    if let Some(repo) = Workspace::get(cx).repo_in(&key.0, &key.1) {
        cx.notify(repo.entity_id());
    }
}

/// Invalidates a checkout in the captured scope. Calls during a load queue one more.
pub fn status_in(cx: &mut App, scope: &ScopeId, repo: &str) -> Task<()> {
    let (tx, rx) = oneshot::channel();
    let path = Workspace::get(cx).path_key_in(scope, repo).to_string();
    let key = (scope.clone(), path);
    bump_status(cx, scope, &key.1);
    let waiters = &mut cx.default_global::<Loading>().waiters;
    if let Some(waiting) = waiters.get_mut(&key) {
        waiting.push(tx);
    } else {
        waiters.insert(key.clone(), vec![tx]);
        notify_status(&key, cx);
        let repo = repo.to_string();
        crate::spawn(cx, async move |cx| {
            let mut pending = Vec::new();
            loop {
                let load = cx.update(|cx| {
                    let Away(n, away) = *cx.default_global::<Away>();
                    let loaded = &mut cx.default_global::<Loaded>().0;
                    // A load while away may miss what no watch sees, so it counts as old.
                    if away {
                        loaded.remove(&key);
                    } else {
                        loaded.insert(key.clone(), n);
                    }
                    if let Some(waiting) = cx.global_mut::<Loading>().waiters.get_mut(&key) {
                        pending.append(waiting);
                    }
                    Workspace::global(cx).update(cx, |w, cx| w.refresh(&key.0, repo.clone(), cx))
                });
                let applied = load.await;
                let done = cx.update(|cx| {
                    let waiters = &mut cx.global_mut::<Loading>().waiters;
                    let done = waiters.get(&key).is_none_or(Vec::is_empty);
                    if done {
                        waiters.remove(&key);
                        notify_status(&key, cx);
                    }
                    done
                });
                if applied || done {
                    pending.drain(..).for_each(|tx| _ = tx.send(()));
                }
                if done {
                    return;
                }
            }
        })
        .detach();
    }
    cx.spawn(async move |_| _ = rx.await)
}

/// `repo`'s status loaded; `moved` when its head or branch did.
pub(crate) fn status_loaded(cx: &mut App, scope: &ScopeId, repo: &str, moved: bool) {
    resource::input(cx, Input::On(On::Status(repo.into())));
    if moved {
        resource::input(cx, Input::Reset(On::Head(repo.into())));
    }
    let mut inputs = BTreeSet::from([On::Status(repo.into())]);
    if moved {
        inputs.insert(On::Head(repo.into()));
    }
    publish(cx, scope, inputs);
}

pub(crate) fn fetched(cx: &mut App, scope: &ScopeId, repo: &str) {
    status_in(cx, scope, repo).detach();
    resource::input(cx, Input::On(On::Fetched(repo.into())));
    publish(cx, scope, [On::Fetched(repo.into())].into());
}

pub(crate) fn mr_remote(cx: &mut App, repo: String) {
    let path = WatchPath::Repo(repo.clone());
    let on = On::MrRemote(repo);
    resource::input(cx, Input::Reset(on.clone()));
    for entry in interests(cx).filter(|entry| entry.scope.is_local() && entry.paths.contains(&path))
    {
        if let Some(feed) = &entry.feed {
            (feed.emit)(on.clone());
        }
    }
}

pub(crate) fn refs(cx: &mut App, scope: &ScopeId, repo: &str) {
    if scope.is_local() {
        resource::input(cx, Input::On(On::Refs(repo.into())));
        let path = Workspace::get(cx).path_key_in(scope, repo).to_owned();
        publish(cx, scope, [On::Refs(path)].into());
    }
    Repo::update_in(cx, scope, repo, |r, cx| {
        if r.branch_names.is_some() {
            r.load_branch_names(cx);
        }
    });
}

/// A check in `repo` ended; its saved result rides on the status event, so the wire stays as it is.
pub(crate) fn checked(cx: &mut App, scope: &ScopeId, repo: &str) {
    let path = Workspace::get(cx).path_key_in(scope, repo).to_owned();
    publish(cx, scope, [On::Status(path)].into());
}

pub(crate) fn saved_file(cx: &mut App, scope: &ScopeId, path: &Path, repo: Option<&str>) {
    publish(
        cx,
        scope,
        [On::File(path.to_string_lossy().into_owned())].into(),
    );
    if let Some(repo) = repo {
        status_in(cx, scope, repo).detach();
    }
}

pub(crate) fn publish(cx: &mut App, scope: &ScopeId, inputs: BTreeSet<On>) {
    resource::input(cx, Input::Scoped(scope, &inputs));
    for entry in interests(cx).filter(|entry| &entry.scope == scope) {
        if let Some(feed) = &entry.feed {
            for input in &inputs {
                if matches!(
                    input,
                    On::Refs(_)
                        | On::Tasks
                        | On::Mission
                        | On::Jira
                        | On::JiraIssue(_)
                        | On::PluginLog
                ) || input
                    .watch()
                    .is_some_and(|path| entry.paths.contains(&path))
                {
                    (feed.emit)(input.clone());
                }
            }
        }
    }
}

pub(crate) fn publish_local(cx: &mut App, on: On) {
    resource::input(
        cx,
        Input::Machine(&crate::calls::Machine::Local, on.clone()),
    );
    for entry in interests(cx).filter(|entry| entry.scope.is_local()) {
        if let Some(feed) = &entry.feed {
            (feed.emit)(on.clone());
        }
    }
}

pub(crate) fn limits_changed(cx: &mut App) {
    publish_local(cx, On::Limits);
}

pub(crate) fn process_definitions_changed(cx: &mut App, scope: &ScopeId, repo: &str) {
    let w = Workspace::get(cx);
    let root = |id: &ScopeId, path: &str| {
        let path = w.path_key_in(id, path);
        let main = w
            .repos_in(id)
            .iter()
            .find(|r| w.path_key_in(id, &r.path) == path)
            .and_then(|r| r.worktree_of.as_deref())
            .or_else(|| {
                w.sessions_in(id)
                    .iter()
                    .flat_map(|s| &s.members)
                    .find(|m| w.path_key_in(id, &m.path) == path)
                    .map(|m| m.repo.as_str())
            });
        w.path_key_in(id, main.unwrap_or(path)).to_owned()
    };
    let main = root(scope, repo);
    let mut targets: HashMap<_, BTreeSet<_>> = HashMap::new();
    for interest in interests(cx).filter(|i| i.scope.is_local()) {
        for path in &interest.paths {
            if let WatchPath::Repo(path) = path
                && (path == repo || root(&interest.scope, path) == main)
            {
                targets
                    .entry(interest.scope.clone())
                    .or_default()
                    .insert(On::ProcessDefinitions(path.clone()));
            }
        }
    }
    for (id, inputs) in targets {
        publish(cx, &id, inputs);
    }
}

pub struct RepoList {
    pub(crate) repos: Vec<RepoInfo>,
    pub(crate) aliases: HashMap<String, String>,
}

impl RepoList {
    /// Resolves checkout aliases on a blocking thread.
    pub fn new(repos: Vec<RepoInfo>) -> Self {
        let aliases = repos
            .iter()
            .filter_map(|r| {
                let real = detached_core::os::canonical(r.path.as_ref()).ok()?;
                let real = real.into_os_string().into_string().ok()?;
                (real != r.path).then(|| (r.path.clone(), real))
            })
            .collect();
        Self { repos, aliases }
    }
}

/// Rescans the folders, where repos and worktrees come and go, then loads every status, 8 at a
/// time. Calls during a pass run one more pass after it.
pub fn rescan(cx: &mut App) {
    pass(cx, true);
}

/// A rescan; without `all`, only the statuses not loaded since the window last lost focus load.
fn pass(cx: &mut App, all: bool) {
    let r = cx.default_global::<Rescan>();
    r.all |= all;
    if r.running {
        r.again = true;
        return;
    }
    r.running = true;
    crate::spawn(cx, async move |cx| {
        loop {
            let (core, listed, all, asked) = cx.update(|cx| {
                let r = cx.global_mut::<Rescan>();
                r.again = false;
                let (listed, all) = (r.listed, mem::take(&mut r.all));
                let asked = Workspace::get(cx).wanted();
                (crate::core(cx).clone(), listed, all, asked)
            });
            let want = asked.clone();
            let (id, list, sessions, others, checkouts) = cx
                .update(|cx| {
                    blocking::run(cx, move || {
                        _ = api::assign_ids(&core);
                        let settings = api::get_settings(&core);
                        let id = pick(&settings.workspaces, want.as_deref());
                        let list = RepoList::new(
                            id.as_deref()
                                .map_or_else(Vec::new, |id| api::list_repos(&core, id)),
                        );
                        let sessions = id.as_deref().map(|id| {
                            detached_core::sessions::list_for(&core, id, &list.repos).map_err(
                                |error| FileProblem {
                                    file: core.data_dir.join("workspaces"),
                                    error: error.to_string(),
                                    backup: None,
                                },
                            )
                        });
                        let mut checkouts = Vec::new();
                        let mut others = Vec::new();
                        for w in &settings.workspaces {
                            if Some(&w.id) == id.as_ref() {
                                let sets = sessions.as_ref().and_then(|s| s.as_ref().ok());
                                checkouts.extend(waiting::checkouts(
                                    &w.id,
                                    &list,
                                    sets.map_or(&[], |s| s.sets.as_slice()),
                                ));
                            } else {
                                let repos = RepoList::new(api::list_repos(&core, &w.id));
                                let sets =
                                    detached_core::sessions::list_for(&core, &w.id, &repos.repos);
                                checkouts.extend(waiting::checkouts(
                                    &w.id,
                                    &repos,
                                    sets.as_ref().map_or(&[], |s| s.sets.as_slice()),
                                ));
                                others.push((w.id.clone(), repos, sets.ok()));
                            }
                        }
                        (id, list, sessions, others, checkouts)
                    })
                })
                .await;
            let repos = cx.update(|cx| {
                let workspace = Workspace::global(cx);
                if cx.global::<Rescan>().listed == listed {
                    workspace.update(cx, |w, cx| {
                        let ids = id
                            .iter()
                            .chain(others.iter().map(|(id, _, _)| id))
                            .cloned()
                            .collect();
                        w.listed(asked, id, list, sessions, cx);
                        for (id, list, sessions) in others {
                            w.listed_backing(ScopeId::local(id), list, sessions, cx);
                        }
                        w.clear_removed(&ids, cx);
                    });
                    waiting::set_checkouts(cx, checkouts);
                    if cx.has_global::<Watch>() {
                        follow(cx);
                    }
                }
                let away = cx.try_global::<Away>().map_or(0, |a| a.0);
                let loaded = cx.try_global::<Loaded>().map(|l| &l.0);
                let w = workspace.read(cx);
                let mut scopes = crate::remote::subscribed(cx);
                scopes.insert(w.local_id().clone());
                let mut seen = HashSet::new();
                let mut repos = Vec::new();
                let mut push = |scope: &ScopeId, path: &str| {
                    let key: StatusKey = (scope.clone(), w.path_key_in(scope, path).to_owned());
                    if (all || loaded.and_then(|l| l.get(&key)).is_none_or(|n| *n < away))
                        && seen.insert(key)
                    {
                        repos.push((scope.clone(), path.to_owned()));
                    }
                };
                for scope in scopes {
                    for repo in w.listed_repos_in(&scope) {
                        push(&scope, &repo.path);
                    }
                }
                for entry in interests(cx).filter(|entry| entry.scope.is_local()) {
                    for path in &entry.paths {
                        if let WatchPath::Repo(path) = path
                            && Path::new(path).is_absolute()
                        {
                            push(&entry.scope, path);
                        }
                    }
                }
                repos
            });
            futures::stream::iter(repos)
                .map(|(scope, repo)| cx.update(|cx| status_in(cx, &scope, &repo)))
                .buffer_unordered(8)
                .collect::<Vec<()>>()
                .await;
            let again = cx.update(|cx| {
                let r = cx.global_mut::<Rescan>();
                r.running = r.again;
                r.again
            });
            if !again {
                return;
            }
        }
    })
    .detach();
}

/// The repos a settings change of workspace `ws` returned: they are listed at once when it is the
/// current one, then rescanned.
pub fn listed(cx: &mut App, ws: Option<String>, list: RepoList) {
    let w = Workspace::global(cx);
    if w.read(cx).wanted() == ws {
        cx.default_global::<Rescan>().listed += 1;
        w.update(cx, |w, cx| w.listed(ws.clone(), ws, list, None, cx));
    }
    rescan(cx);
}

/// A switch: a listing already on its way is for the workspace left, so it is dropped.
pub(crate) fn relist(cx: &mut App) {
    cx.default_global::<Rescan>().listed += 1;
    rescan(cx);
}

/// Whether a rescan runs.
pub fn rescanning(cx: &App) -> bool {
    cx.try_global::<Rescan>().is_some_and(|r| r.running)
}

/// The window came forward: the folders are rescanned with every status loaded before the window
/// last lost focus or while it was away, a resource older than its policy allows reloads, and the
/// watcher is set again, which brings back a watch the OS dropped and reads the excludes again.
pub fn activated(cx: &mut App) {
    cx.default_global::<Away>().1 = false;
    cx.default_global::<Activations>();
    cx.update_global::<Activations, _>(|a, _| a.0 += 1);
    pass(cx, false);
    resource::input(cx, Input::Activated);
    if cx.has_global::<Watch>() {
        cx.global_mut::<Watch>().rearm = true;
        follow(cx);
    }
}

#[derive(Default)]
struct Activations(u64);

impl Global for Activations {}

/// Calls `f` each time the window comes forward, for what no watcher sees.
pub fn on_activated<V: 'static>(
    cx: &mut Context<V>,
    f: impl Fn(&mut V, &mut Context<V>) + 'static,
) -> Subscription {
    cx.default_global::<Activations>();
    cx.observe_global::<Activations>(f)
}

/// Calls `f` each time the window comes forward, for app-level observers.
pub fn on_activated_app(cx: &mut App, f: impl Fn(&mut App) + 'static) -> Subscription {
    cx.default_global::<Activations>();
    cx.observe_global::<Activations>(f)
}

/// The window lost focus: what changes until it comes back may escape the watcher, so activation
/// reloads every status loaded before or meanwhile.
pub fn deactivated(cx: &mut App) {
    let away = cx.default_global::<Away>();
    (away.0, away.1) = (away.0 + 1, true);
}

/// Whether the window shows: polls tick only while it does.
pub fn set_visible(cx: &mut App, visible: bool) {
    cx.set_global(Visible(visible));
}

pub(crate) fn visible(cx: &App) -> bool {
    cx.try_global::<Visible>().is_none_or(|v| v.0)
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub(crate) enum WatchPath {
    Repo(String),
    File(String),
}

impl WatchPath {
    fn initial(&self) -> On {
        match self {
            Self::Repo(repo) => On::RepoWatched(repo.clone()),
            Self::File(file) => On::File(file.clone()),
        }
    }
}

pub(crate) type WatchSet = BTreeSet<WatchPath>;

#[derive(Default)]
pub(crate) struct Interests(HashMap<EntityId, WatchInterest>);

impl Global for Interests {}

struct WatchInterest {
    scope: ScopeId,
    paths: WatchSet,
    feed: Option<WatchFeed>,
}

struct WatchFeed {
    ready: RefCell<WatchSet>,
    emit: Box<dyn Fn(On)>,
}

fn register(scope: ScopeId, paths: WatchSet, feed: Option<WatchFeed>, cx: &mut App) -> Entity<()> {
    let key = cx.new(|_| ());
    let id = key.entity_id();
    cx.observe_release(&key, move |_, cx| {
        cx.default_global::<Interests>().0.remove(&id);
    })
    .detach();
    cx.default_global::<Interests>()
        .0
        .insert(id, WatchInterest { scope, paths, feed });
    key
}

pub(crate) fn hold(scope: ScopeId, paths: WatchSet, cx: &mut App) -> Entity<()> {
    register(scope, paths, None, cx)
}

pub(crate) fn watch_client(
    scope: ScopeId,
    emit: impl Fn(On) + 'static,
    cx: &mut App,
) -> Entity<()> {
    let feed = WatchFeed {
        ready: RefCell::default(),
        emit: Box::new(emit),
    };
    register(scope, WatchSet::new(), Some(feed), cx)
}

pub(crate) fn set_watches(key: &Entity<()>, paths: WatchSet, cx: &mut App) {
    let entry = &cx.global::<Interests>().0[&key.entity_id()];
    if entry.paths != paths {
        let entry = cx
            .global_mut::<Interests>()
            .0
            .get_mut(&key.entity_id())
            .expect("live watch registration");
        if let Some(feed) = &entry.feed {
            feed.ready.borrow_mut().retain(|path| paths.contains(path));
        }
        entry.paths = paths;
    }
}

fn interests(cx: &App) -> impl Iterator<Item = &WatchInterest> {
    cx.try_global::<Interests>()
        .into_iter()
        .flat_map(|interests| interests.0.values())
}

pub(crate) fn held_watches(scope: &ScopeId, cx: &App) -> WatchSet {
    interests(cx)
        .filter(|entry| &entry.scope == scope)
        .flat_map(|entry| entry.paths.iter().cloned())
        .collect()
}

type OnDir = Rc<dyn Fn(&mut App)>;

#[derive(Default)]
struct DirWatchers(Vec<(String, OnDir)>);

impl Global for DirWatchers {}

/// Watches `dir` through the shared file watcher; `on_change` runs on the UI thread when it changes.
pub fn watch_dir(dir: &Path, on_change: impl Fn(&mut App) + 'static, cx: &mut App) {
    cx.default_global::<DirWatchers>()
        .0
        .push((dir.to_string_lossy().into_owned(), Rc::new(on_change)));
    if cx.has_global::<Watch>() {
        follow(cx);
    }
}

#[derive(Clone, Default, PartialEq)]
struct Watched {
    repos: BTreeMap<String, RepoInfo>,
    targets: HashMap<String, HashSet<StatusKey>>,
    worktrees: BTreeSet<String>,
    files: BTreeMap<String, HashSet<ScopeId>>,
    dirs: BTreeSet<String>,
}

impl Watched {
    fn new(cx: &App) -> Self {
        let w = Workspace::get(cx);
        let mut plan = Self::default();
        let mut repo = |scope: &ScopeId, info: &RepoInfo, worktree: bool| {
            let path = w.path_key_in(scope, &info.path).to_owned();
            plan.targets
                .entry(path.clone())
                .or_default()
                .insert((scope.clone(), info.path.clone()));
            plan.repos.entry(path.clone()).or_insert_with(|| RepoInfo {
                path: path.clone(),
                ..info.clone()
            });
            if worktree {
                plan.worktrees.insert(path);
            }
        };
        let local = w.local_id();
        for info in w.listed_repos_in(local) {
            repo(local, info, false);
        }
        for info in waiting::repos(cx) {
            for (workspace, _) in waiting::Waiting::get(cx).places(&info.path) {
                repo(&ScopeId::local(workspace.clone()), info, false);
            }
        }
        for info in w.local_session_repos() {
            repo(local, info, true);
        }
        for entry in interests(cx).filter(|entry| entry.scope.is_local()) {
            if entry.feed.is_some() {
                for info in w.listed_repos_in(&entry.scope) {
                    repo(&entry.scope, info, false);
                }
            }
            for path in &entry.paths {
                match path {
                    WatchPath::Repo(path) if Path::new(path).is_absolute() => {
                        let info = w
                            .listed_repos_in(&entry.scope)
                            .chain(waiting::repos(cx))
                            .find(|info| &info.path == path)
                            .cloned()
                            .unwrap_or_else(|| RepoInfo {
                                path: path.clone(),
                                name: String::new(),
                                folder: path.clone(),
                                worktree_of: None,
                                read_only: false,
                            });
                        repo(&entry.scope, &info, true);
                    }
                    WatchPath::File(path) if Path::new(path).is_absolute() => {
                        plan.files
                            .entry(path.clone())
                            .or_default()
                            .insert(entry.scope.clone());
                    }
                    _ => {}
                }
            }
        }
        plan.dirs = crate::plugins::dev_dirs(cx);
        if let Some(dirs) = cx.try_global::<DirWatchers>() {
            plan.dirs.extend(dirs.0.iter().map(|(dir, _)| dir.clone()));
        }
        plan
    }
}

struct Watch {
    watcher: Arc<Watcher>,
    applied: Option<Watched>,
    rearm: bool,
    busy: bool,
    errors: HashSet<String>,
    _subscriptions: [Subscription; 4],
}

impl Global for Watch {}

/// Starts the watcher for the local workspace and connected clients.
pub fn watch(cx: &mut App) {
    if cx.has_global::<Watch>() {
        return;
    }
    let (tx, mut rx) = mpsc::unbounded();
    let watcher = match Watcher::new(move |b| _ = tx.unbounded_send(b)) {
        Ok(watcher) => watcher,
        Err(e) => return watch_notice(e.to_string(), cx),
    };
    let workspace = cx.observe(&Workspace::global(cx), |_, cx| follow(cx));
    let projection = cx.subscribe(
        &Workspace::global(cx),
        |_, event: &ProjectionChanged, cx| {
            if matches!(event, ProjectionChanged::Listing(_)) {
                follow(cx);
            }
        },
    );
    let interests = cx.observe_global::<Interests>(follow);
    cx.default_global::<crate::plugins::DevDirs>();
    let dev_dirs = cx.observe_global::<crate::plugins::DevDirs>(follow);
    cx.set_global(Watch {
        watcher: Arc::new(watcher),
        applied: None,
        rearm: false,
        busy: false,
        errors: HashSet::new(),
        _subscriptions: [workspace, projection, interests, dev_dirs],
    });
    follow(cx);
    crate::spawn(cx, async move |cx| {
        while let Some(b) = rx.next().await {
            cx.update(|cx| changed(cx, b));
        }
    })
    .detach();
}

/// Whether the watcher watches the workspace as it is now.
pub fn watching(cx: &App) -> bool {
    cx.try_global::<Watch>().is_some_and(|watch| {
        !watch.busy && !watch.rearm && watch.applied.as_ref() == Some(&Watched::new(cx))
    })
}

fn follow(cx: &mut App) {
    let want = Watched::new(cx);
    let watch = cx.global_mut::<Watch>();
    if watch.busy {
        return;
    }
    if !watch.rearm && watch.applied.as_ref() == Some(&want) {
        watches_ready(cx);
        return;
    }
    watch.busy = true;
    watch.rearm = false;
    let watcher = watch.watcher.clone();
    let repos: Vec<_> = want.repos.values().cloned().collect();
    let paths: Vec<_> = want.worktrees.iter().cloned().collect();
    let files = want.files.keys().cloned().collect();
    let dirs = want.dirs.clone();
    let set = blocking::run(cx, move || watcher.set_all(&repos, &paths, &files, &dirs));
    crate::spawn(cx, async move |cx| {
        set.await;
        cx.update(|cx| {
            let current = Watched::new(cx);
            let watch = cx.global_mut::<Watch>();
            watch.busy = false;
            let before = watch.applied.replace(want.clone());
            if want == current {
                for path in &want.worktrees {
                    for target @ (scope, repo) in &want.targets[path] {
                        if before.as_ref().is_none_or(|b| {
                            !b.worktrees.contains(path) || !b.targets[path].contains(target)
                        }) {
                            status_in(cx, scope, repo).detach();
                        }
                    }
                }
                for (path, scopes) in &want.files {
                    for scope in scopes {
                        if before
                            .as_ref()
                            .and_then(|b| b.files.get(path))
                            .is_none_or(|scopes| !scopes.contains(scope))
                        {
                            publish(cx, scope, [On::File(path.clone())].into());
                        }
                    }
                }
            }
            follow(cx);
        });
    })
    .detach();
}

fn watches_ready(cx: &App) {
    for entry in interests(cx) {
        if let Some(feed) = &entry.feed {
            let mut ready = feed.ready.borrow_mut();
            for path in entry.paths.difference(&ready) {
                (feed.emit)(path.initial());
            }
            ready.clone_from(&entry.paths);
        }
    }
}

fn changed(cx: &mut App, b: Batch) {
    let seen = &mut cx.global_mut::<Watch>().errors;
    let mut errors = b.errors.into_iter().filter(|e| seen.insert(e.clone()));
    if let Some(first) = errors.next() {
        let more = errors.count();
        let body = if more == 0 {
            first
        } else {
            format!("{first}\n{more} more watch errors")
        };
        watch_notice(body, cx);
    }
    let want = Watched::new(cx);
    let targets = |paths: BTreeSet<String>| {
        paths
            .into_iter()
            .filter_map(|path| want.targets.get(&path))
            .flatten()
    };
    for (scope, repo) in targets(b.repos) {
        status_in(cx, scope, repo).detach();
    }
    for (scope, repo) in targets(b.refs) {
        refs(cx, scope, repo);
    }
    for path in b.files {
        if let Some(scopes) = want.files.get(&path) {
            for scope in scopes {
                publish(cx, scope, [On::File(path.clone())].into());
            }
        }
    }
    if !b.dirs.is_empty() {
        let callbacks: Vec<_> = cx
            .try_global::<DirWatchers>()
            .into_iter()
            .flat_map(|w| &w.0)
            .filter(|(dir, _)| b.dirs.contains(dir))
            .map(|(_, f)| f.clone())
            .collect();
        for f in callbacks {
            f(cx);
        }
        if !crate::plugins::dev_dirs(cx).is_disjoint(&b.dirs) {
            crate::plugins::dev_changed(cx, b.dirs);
        }
    }
}

fn watch_notice(body: String, cx: &mut App) {
    let notice = Notice {
        level: Level::Warn,
        title: "File watching is incomplete".into(),
        body: Some(body),
        ..Notice::default()
    };
    crate::activity::notify(notice, cx);
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::wait_until;

    #[cfg(unix)]
    #[gpui::test]
    fn waiting_and_council_share_rounds_for_a_checkout_alias(cx: &mut TestAppContext) {
        use detached_core::git::testutil::Sandbox;

        let sb = Sandbox::new();
        sb.git(sb.dir.path(), &["init", "-q", "repo"]);
        sb.commit(&sb.path("repo"), "f", "base\n", "initial");
        let alias = sb.path("alias");
        std::os::unix::fs::symlink(sb.path("repo"), &alias).unwrap();
        let alias = alias.display().to_string();
        sb.state.add_folder(None, alias.clone()).unwrap();
        let other = sb.state.save_workspace("Other".into(), None).unwrap();
        cx.update(|cx| crate::init(Arc::new(sb.state), cx));
        wait_until(cx, |cx| crate::settings::loaded(cx) && !rescanning(cx));
        let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
        let rounds = cx.update(|cx| crate::council::rounds(cx, &alias));
        wait_until(cx, |cx| {
            waiting::Waiting::get(cx).rounds(&alias, cx).is_some()
        });
        cx.read(|cx| {
            let indexed = waiting::Waiting::get(cx).rounds(&alias, cx).unwrap();
            assert!(std::ptr::eq(
                indexed,
                rounds.read(cx).value.as_ref().unwrap()
            ));
        });
        cx.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
        wait_until(cx, |cx| {
            Workspace::get(cx).id() == Some(&other) && !rescanning(cx)
        });
        let path = cx.read(|cx| Workspace::get(cx).path_key_in(&scope, &alias).to_owned());
        cx.read(|cx| {
            let watched = Watched::new(cx);
            assert!(watched.targets[&path].contains(&(scope.clone(), alias.clone())));
            assert!(watched.worktrees.is_empty());
        });
        let (tx, mut updates) = mpsc::unbounded();
        let _client = cx.update(|cx| {
            let client = watch_client(scope.clone(), move |on| _ = tx.unbounded_send(on), cx);
            assert!(held_watches(&scope, cx).is_empty());
            refs(cx, &scope, &alias);
            assert!(rounds.read(cx).loading());
            client
        });
        assert!(updates.try_recv().unwrap() == On::Refs(path));
    }

    #[cfg(unix)]
    #[gpui::test]
    fn host_edits_reload_two_clients_and_closing_one_preserves_the_other_watch(
        cx: &mut TestAppContext,
    ) {
        use detached_core::git::testutil::Sandbox;

        use crate::remote::{LinkState, Remote};
        use crate::resource::{Interest, Policy};

        let sb = Sandbox::new();
        sb.git(sb.dir.path(), &["init", "-q", "repo"]);
        let path = sb.path("repo");
        sb.commit(&path, "f", "base\n", "initial");
        let repo = path.display().to_string();
        let file = path.join("f");
        sb.state.add_folder(None, repo.clone()).unwrap();
        let other = sb.state.save_workspace("Other".into(), None).unwrap();
        let mut host = cx.new_app();
        host.update(|cx| crate::init(Arc::new(sb.state), cx));
        wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !rescanning(cx)
        });
        let local = host.read(|cx| Workspace::get(cx).local_id().clone());
        host.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx));
        });
        wait_until(&mut host, |cx| {
            Workspace::get(cx).local_id().workspace == other && !rescanning(cx)
        });
        let _first_dir = crate::boot(cx);
        let mut second = cx.new_app();
        let _second_dir = crate::boot(&mut second);
        let connect = |host: &TestAppContext, app: &mut TestAppContext| {
            let remote = host.read(|server| {
                app.update(|cx| {
                    Remote::loopback("host".into(), local.workspace.clone(), server, cx)
                })
            });
            wait_until(app, |cx| remote.read(cx).state() == &LinkState::Online);
            remote
        };
        let first = connect(&host, cx);
        let last = connect(&host, &mut second);
        let file_interest = cx.update(|cx| {
            let scope = first.read(cx).scope().clone();
            let repo = repo.clone();
            let r = resource::named(
                cx,
                scope,
                "file counts".into(),
                Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![On::File(file.display().to_string())],
                move |scope, cx| scope.working_line_counts(cx, repo.clone()),
            );
            Interest::new(r, cx)
        });
        let repo_interest = second.update(|cx| {
            let scope = last.read(cx).scope().id().clone();
            Workspace::global(cx).update(cx, |w, cx| w.switch_scope(&scope, cx));
            let r = crate::repo::working_line_counts(cx, &repo);
            Interest::new(r, cx)
        });
        let repo_watch = WatchPath::Repo(repo.clone());
        let file_watch = WatchPath::File(file.display().to_string());
        let _shared_repo = cx.update(|cx| {
            let scope = first.read(cx).scope().id().clone();
            hold(scope, [repo_watch.clone()].into(), cx)
        });
        wait_until(&mut host, |cx| {
            held_watches(&local, cx) == [repo_watch.clone(), file_watch.clone()].into()
                && watching(cx)
        });
        std::fs::write(&file, "base\none\n").unwrap();
        let lines = |i: &Interest<detached_core::types::WorkingLineCounts>, cx: &App| {
            i.read(cx)
                .value
                .as_ref()
                .and_then(|counts| counts.get("f"))
                .copied()
                .flatten()
        };
        crate::wait_watched(cx, |cx| lines(&file_interest, cx) == Some((1, 0)));
        crate::wait_watched(&mut second, |cx| lines(&repo_interest, cx) == Some((1, 0)));

        drop(first);
        cx.update(|_| {});
        wait_until(&mut host, |cx| {
            held_watches(&local, cx) == [repo_watch.clone()].into() && watching(cx)
        });
        let mirrored_status = |cx: &App| Repo::get(cx, &repo).and_then(|r| r.status.clone());
        crate::wait_on(
            &mut second,
            std::time::Duration::from_secs(30),
            |cx| {
                (
                    mirrored_status(cx),
                    host.read(|cx| Repo::get_in(cx, &local, &repo).and_then(|r| r.status.clone())),
                )
            },
            |(status, _)| {
                status
                    .as_ref()
                    .and_then(|result| result.as_ref().ok())
                    .is_some_and(|s| s.changes.len() == 1)
            },
        );
        let before = second.read(mirrored_status);
        std::fs::write(&file, "base\none\ntwo\n").unwrap();
        crate::wait_watched(&mut second, |cx| lines(&repo_interest, cx) == Some((2, 0)));
        assert_eq!(second.read(mirrored_status), before);
        assert_eq!(cx.read(|cx| lines(&file_interest, cx)), Some((1, 0)));

        let first = connect(&host, cx);
        wait_until(cx, |cx| lines(&file_interest, cx) == Some((2, 0)));
        wait_until(&mut host, |cx| {
            held_watches(&local, cx).contains(&file_watch) && watching(cx)
        });
        drop(first);
        cx.update(|_| {});
        drop(last);
        second.update(|_| {});
        crate::wait_on(
            &mut host,
            std::time::Duration::from_secs(30),
            |cx| (held_watches(&local, cx), watching(cx)),
            |(paths, ready)| paths.is_empty() && *ready,
        );
        host.read(|cx| {
            let watch = cx.global::<Watch>().applied.as_ref().unwrap();
            assert!(watch.worktrees.is_empty());
        });
    }

    #[gpui::test]
    fn a_refused_watch_raises_one_warning(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        cx.update(|cx| {
            watch(cx);
            for _ in 0..2 {
                changed(
                    cx,
                    Batch {
                        errors: ["watch refused for settings".into()].into(),
                        ..Batch::default()
                    },
                );
            }
            let notices = &Activity::global(cx).read(cx).notices;
            assert_eq!(notices.len(), 1);
            assert_eq!(notices[0].level, Level::Warn);
            assert_eq!(notices[0].title, "File watching is incomplete");
            assert_eq!(
                notices[0].body.as_deref(),
                Some("watch refused for settings")
            );
        });
    }

    #[gpui::test]
    fn activation_loads_the_statuses_loaded_before_the_window_went_away_and_a_rescan_all(
        cx: &mut TestAppContext,
    ) {
        let sb = detached_core::git::testutil::Sandbox::new();
        let repo = sb.path("ws/a");
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        let detached_core::git::testutil::Sandbox { dir: _dir, state } = sb;
        state
            .add_folder(None, repo.parent().unwrap().display().to_string())
            .unwrap();
        cx.update(|cx| crate::init(std::sync::Arc::new(state), cx));
        wait_until(cx, |cx| {
            !rescanning(cx) && cx.try_global::<Loaded>().is_some()
        });
        let loads = std::rc::Rc::new(std::cell::Cell::new(0));
        let n = loads.clone();
        let _s = cx.update(|cx| {
            cx.subscribe(&Workspace::global(cx), move |_, e, _| {
                if matches!(e, crate::workspace::Event::Status(_)) {
                    n.set(n.get() + 1)
                }
            })
        });
        let run = |cx: &mut TestAppContext, f: fn(&mut App)| {
            cx.update(f);
            wait_until(cx, |cx| !rescanning(cx));
            loads.get()
        };
        assert_eq!(run(cx, activated), 0);
        cx.update(deactivated);
        assert_eq!(run(cx, activated), 1);
        assert_eq!(run(cx, activated), 1);
        cx.update(deactivated);
        let repo = cx.read(|cx| Workspace::get(cx).repos()[0].path.clone());
        let load = cx.update(|cx| status(cx, &repo));
        cx.foreground_executor().block_test(load);
        assert_eq!(run(cx, activated), 3, "a load while away counts as old");
        assert_eq!(run(cx, rescan), 4);
    }

    #[gpui::test]
    fn activated_with_watcher_reloads_watched_status_once_and_does_not_reemit_file_events(
        cx: &mut TestAppContext,
    ) {
        let sb = detached_core::git::testutil::Sandbox::new();
        let path = sb.path("ws/a");
        std::fs::create_dir_all(&path).unwrap();
        sb.git(&path, &["init", "-q"]);
        sb.commit(&path, "f", "base\n", "initial");
        let file = path.join("f").display().to_string();
        let wt = sb.path("wt").display().to_string();
        sb.git(&path, &["worktree", "add", "-qb", "topic", &wt]);
        let detached_core::git::testutil::Sandbox { dir: _dir, state } = sb;
        state
            .add_folder(None, path.parent().unwrap().display().to_string())
            .unwrap();
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| {
            !rescanning(cx) && cx.try_global::<Loaded>().is_some()
        });
        let (scope, repo) = cx.read(|cx| {
            let w = Workspace::get(cx);
            (w.scope().clone(), w.repos()[0].path.clone())
        });
        let (_repo_watch, _file_interest, file_res) = cx.update(|cx| {
            watch(cx);
            let repo_watch = hold(
                scope.id().clone(),
                [WatchPath::Repo(repo.clone()), WatchPath::Repo(wt.clone())].into(),
                cx,
            );
            let r = resource::named(
                cx,
                scope,
                "watch-file-test".into(),
                crate::resource::Policy {
                    fresh_for: None,
                    poll: None,
                },
                vec![On::File(file)],
                |_, _| Task::ready(Ok(())),
            );
            let held = crate::resource::Interest::new(r.clone(), cx);
            (repo_watch, held, r)
        });
        wait_until(cx, |cx| {
            watching(cx)
                && !rescanning(cx)
                && !status_loading(cx, &repo)
                && !status_loading(cx, &wt)
                && !file_res.read(cx).loading()
        });
        cx.run_until_parked();
        let file_before = cx.read(|cx| file_res.read(cx).loads());
        let status_loads = std::rc::Rc::new(RefCell::new(Vec::<String>::new()));
        let seen_status = status_loads.clone();
        let _sub = cx.update(|cx| {
            cx.subscribe(&Workspace::global(cx), move |_, e, _| {
                if let crate::workspace::Event::Status(p) = e {
                    seen_status.borrow_mut().push(p.clone());
                }
            })
        });

        cx.update(activated);
        wait_until(cx, |cx| {
            !rescanning(cx)
                && watching(cx)
                && !status_loading(cx, &repo)
                && !status_loading(cx, &wt)
        });
        cx.run_until_parked();
        assert!(status_loads.borrow().is_empty());
        assert_eq!(cx.read(|cx| file_res.read(cx).loads()), file_before);

        cx.update(deactivated);
        cx.update(activated);
        wait_until(cx, |cx| {
            !rescanning(cx)
                && watching(cx)
                && !status_loading(cx, &repo)
                && !status_loading(cx, &wt)
        });
        cx.run_until_parked();
        let mut got = status_loads.borrow().clone();
        got.sort();
        let mut want = vec![repo, wt];
        want.sort();
        assert_eq!(got, want);
        assert_eq!(cx.read(|cx| file_res.read(cx).loads()), file_before);
    }

    #[gpui::test]
    fn rescans_called_before_a_pass_starts_fold_into_it(cx: &mut TestAppContext) {
        let _dir = crate::boot(cx);
        cx.update(|cx| {
            (0..3).for_each(|_| rescan(cx));
            let r = cx.global::<Rescan>();
            assert!(r.running && r.again);
        });
        wait_until(cx, |cx| !rescanning(cx));
        assert!(!cx.read(|cx| cx.global::<Rescan>().again));
    }

    #[gpui::test]
    fn older_status_loads_are_rejected_and_other_repos_stay_independent(cx: &mut TestAppContext) {
        cx.update(|cx| {
            let scope = ScopeId::local("workspace".into());
            let a1 = bump_status(cx, &scope, "/a");
            let b1 = bump_status(cx, &scope, "/b");
            let a2 = bump_status(cx, &scope, "/a");
            assert!(!accept_status(cx, &scope, "/a", a1));
            assert!(accept_status(cx, &scope, "/a", a2));
            assert!(accept_status(cx, &scope, "/b", b1));
            // An alias resolving to the canonical key supersedes older loads on it.
            let alias = bump_status(cx, &scope, "/alias");
            assert!(accept_status(cx, &scope, "/b", alias));
            assert!(!accept_status(cx, &scope, "/b", b1));
        });
    }

    #[gpui::test]
    fn watch_dir_notifies_on_edits(cx: &mut TestAppContext) {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let dir = crate::boot(cx);
        let watched = dir.path().join("themes");
        std::fs::create_dir_all(&watched).unwrap();
        let hits = Arc::new(AtomicUsize::new(0));
        let count = hits.clone();
        cx.update(|cx| {
            watch_dir(
                &watched,
                move |_| _ = count.fetch_add(1, Ordering::SeqCst),
                cx,
            );
            watch(cx);
        });
        wait_until(cx, watching);
        std::fs::write(watched.join("a.json"), "{}").unwrap();
        crate::wait_watched(cx, |_| hits.load(Ordering::SeqCst) >= 1);
    }
}
