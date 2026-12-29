//! The one place that decides what is stale: a job's end or a write, the rescan, window activation,
//! time and the watcher.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::mem;
use std::path::Path;
use std::time::{Duration, Instant};

use detached_core::api;
use detached_core::settings::FileProblem;
use detached_core::state::AppState;
use detached_core::types::RepoInfo;
use futures::StreamExt;
use futures::channel::oneshot;
use gpui::{App, BorrowAppContext, Global, Subscription, Task};

use crate::activity::{Activity, OpEnded};
use crate::blocking;
use crate::calls::ScopeId;
use crate::repo::Repo;
use crate::resource::{self, Input, On};
use crate::waiting;
use crate::workspace::{self, Asked, Found, Listed, Workspace};

mod interests;
mod watching;
#[cfg(test)]
pub(crate) use interests::hold;
use interests::interests;
pub(crate) use interests::{
    Interests, WatchPath, WatchSet, held_watches, hold_for, set_watches, watch_client,
};
use watching::{Watch, follow, watched};
pub use watching::{watch, watch_dir, watching};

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

pub(super) fn status_seq(cx: &App) -> u64 {
    cx.try_global::<Loading>().map_or(0, |l| l.seq)
}

pub(super) fn status_started_since(cx: &App, scope: &ScopeId, path: &str, since: u64) -> bool {
    cx.try_global::<Loading>().is_some_and(|l| {
        let key = (scope.clone(), path.to_owned());
        l.waiters.contains_key(&key) || l.latest.get(&key).is_some_and(|&s| s > since)
    })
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

/// How many times the window lost focus, and since when it is away now.
#[derive(Default)]
struct Away(u64, Option<Instant>);

impl Global for Away {}

/// An absence shorter than this leaves to the watcher what it watches.
const SHORT: Duration = Duration::from_secs(5 * 60);

/// Each repo's `Away` count when its last status load began; one less if the window was away then,
/// as the load may miss what no watch sees.
#[derive(Default)]
struct Loaded(HashMap<StatusKey, u64>);

impl Global for Loaded {}

/// The statuses a pass loads.
#[derive(Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Which {
    /// Of those loaded before the window went away, the ones of the mission on screen and those the
    /// watcher does not see whole.
    #[default]
    Unseen,
    /// Those loaded before the window went away.
    Old,
    All,
}

#[derive(Default)]
struct Rescan {
    running: bool,
    again: bool,
    next_status: u64,
    statuses: Vec<(u64, Task<()>)>,
    /// What the next pass loads.
    which: Which,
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
                    let n = n - u64::from(away.is_some());
                    cx.default_global::<Loaded>().0.insert(key.clone(), n);
                    if let Some(waiting) = cx.global_mut::<Loading>().waiters.get_mut(&key) {
                        pending.append(waiting);
                    }
                    Workspace::sources(cx).update(cx, |s, cx| s.refresh(&key.0, repo.clone(), cx))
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

/// `repo`'s status, read here or projected by its host, is not what it was.
pub(crate) fn status_changed(cx: &mut App, scope: &ScopeId, repo: &str) {
    let changed = [On::Changed(repo.into())].into();
    resource::input(cx, Input::Scoped(scope, &changed));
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

fn family_root<'a>(w: workspace::View<'a>, scope: &ScopeId, repo: &'a str) -> &'a str {
    let path = w.path_key_in(scope, repo);
    let main = w
        .listed_repos_in(scope)
        .find(|r| w.path_key_in(scope, &r.path) == path)
        .and_then(|r| r.worktree_of.as_deref())
        .or_else(|| {
            w.sessions_in(scope)
                .iter()
                .flat_map(|s| &s.members)
                .find(|m| w.path_key_in(scope, &m.path) == path)
                .map(|m| m.repo.as_str())
        });
    w.path_key_in(scope, main.unwrap_or(path))
}

pub(crate) fn status_family(cx: &mut App, scope: &ScopeId, repo: &str) {
    let paths = {
        let w = Workspace::get(cx);
        let key = family_root(w, scope, repo);
        let mut seen = HashSet::new();
        let family = w
            .listed_repos_in(scope)
            .filter(|r| w.path_key_in(scope, r.worktree_of.as_deref().unwrap_or(&r.path)) == key)
            .map(|r| r.path.as_str());
        std::iter::once(repo)
            .chain(family)
            .chain(std::iter::once(key))
            .filter(|p| seen.insert(w.path_key_in(scope, p).to_owned()))
            .map(str::to_owned)
            .collect::<Vec<_>>()
    };
    for path in paths {
        status_in(cx, scope, &path).detach();
    }
}

pub(crate) fn fetched_family(cx: &mut App, scope: &ScopeId, repo: &str) {
    let w = Workspace::get(cx);
    let path = w.path_key_in(scope, repo);
    let key = family_root(w, scope, repo);
    let mut paths: Vec<_> = w
        .listed_repos_in(scope)
        .filter(|r| w.path_key_in(scope, r.worktree_of.as_deref().unwrap_or(&r.path)) == key)
        .map(|r| r.path.clone())
        .collect();
    let mut seen: HashSet<_> = paths
        .iter()
        .map(|p| w.path_key_in(scope, p).to_owned())
        .collect();
    if paths.is_empty() {
        seen.insert(path.to_owned());
        paths.push(repo.to_owned());
    }
    let extra: Vec<_> = w
        .sessions_in(scope)
        .iter()
        .flat_map(|s| &s.members)
        .filter(|m| w.path_key_in(scope, &m.repo) == key)
        .filter(|m| seen.insert(w.path_key_in(scope, &m.path).to_owned()))
        .map(|m| m.path.clone())
        .collect();
    for path in paths {
        fetched(cx, scope, &path);
    }
    for path in extra {
        let on = On::Fetched(path);
        resource::input(cx, Input::On(on.clone()));
        publish(cx, scope, [on].into());
    }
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

pub(crate) fn mr_remotes(cx: &mut App) {
    let mut paths = BTreeSet::new();
    let w = Workspace::get(cx);
    for scope in local_scopes(cx) {
        paths.extend(w.listed_repos_in(&scope).map(|r| r.path.clone()));
        let members = w.sessions_in(&scope).iter().flat_map(|s| &s.members);
        paths.extend(members.map(|m| m.path.clone()));
    }
    for entry in interests(cx).filter(|entry| entry.scope.is_local()) {
        for path in &entry.paths {
            if let WatchPath::Repo(path) = path {
                paths.insert(path.clone());
            }
        }
    }
    for repo in paths {
        mr_remote(cx, repo);
    }
}

pub(crate) fn refs(cx: &mut App, scope: &ScopeId, repo: &str) {
    refs_moved(cx, scope, repo, &[None].into());
}

fn refs_moved(cx: &mut App, scope: &ScopeId, repo: &str, moved: &BTreeSet<Option<String>>) {
    if scope.is_local() {
        let each = moved.iter().map(|name| On::Ref(repo.into(), name.clone()));
        resource::input(cx, Input::Scoped(scope, &each.collect()));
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
                        | On::Jira
                        | On::JiraIssue(_)
                        | On::Plugins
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

pub(crate) fn publish_local(cx: &mut App, inputs: BTreeSet<On>) {
    if inputs.is_empty() {
        return;
    }
    resource::input(cx, Input::Machine(&crate::calls::Machine::Local, &inputs));
    for entry in interests(cx).filter(|entry| entry.scope.is_local()) {
        if let Some(feed) = &entry.feed {
            for on in &inputs {
                (feed.emit)(on.clone());
            }
        }
    }
}

pub(crate) fn plugin(cx: &mut App, scope: &detached_core::plugins::Scope, on: On) {
    let inputs = [on].into();
    match scope {
        detached_core::plugins::Scope::Global => publish_local(cx, inputs),
        detached_core::plugins::Scope::Workspace(ws) => {
            publish(cx, &ScopeId::local(ws.clone()), inputs);
        }
    }
}

fn local_scopes(cx: &App) -> HashSet<ScopeId> {
    let mut scopes = crate::remote::subscribed(cx);
    scopes.extend(Workspace::all(cx).map(|w| w.local_id().clone()));
    scopes
}

pub(crate) fn limits_changed(cx: &mut App) {
    publish_local(cx, [On::Limits].into());
}

/// `repo` and all other checkouts of its repository on this computer.
pub(crate) fn checkouts_of(cx: &App, repo: &str) -> BTreeSet<String> {
    let listed = Workspace::all(cx).flat_map(|w| {
        let id = w.local_id();
        let main = family_root(w, id, repo).to_owned();
        let of = move |r: &&RepoInfo| family_root(w, id, &r.path) == main;
        w.repos_in(id).iter().filter(of).map(|r| r.path.clone())
    });
    listed.chain([repo.to_owned()]).collect()
}

fn family_targets(cx: &App, scope: &ScopeId, repo: &str) -> HashMap<ScopeId, BTreeSet<String>> {
    let w = Workspace::get(cx);
    let main = family_root(w, scope, repo);
    let mut targets: HashMap<ScopeId, BTreeSet<String>> = HashMap::new();
    for interest in interests(cx).filter(|i| i.scope.is_local()) {
        for path in &interest.paths {
            if let WatchPath::Repo(path) = path
                && (path == repo || family_root(w, &interest.scope, path) == main)
            {
                targets
                    .entry(interest.scope.clone())
                    .or_default()
                    .insert(path.clone());
            }
        }
    }
    targets
}

pub(crate) fn forge(cx: &mut App, scope: &ScopeId, repo: &str, on: fn(String) -> On) {
    let mut targets = family_targets(cx, scope, repo);
    targets
        .entry(scope.clone())
        .or_default()
        .insert(repo.to_owned());
    for (id, paths) in targets {
        publish(cx, &id, paths.into_iter().map(on).collect());
    }
}

pub(crate) fn process_definitions_changed(cx: &mut App, scope: &ScopeId, repo: &str) {
    for (id, paths) in family_targets(cx, scope, repo) {
        let inputs = paths.into_iter().map(On::ProcessDefinitions).collect();
        publish(cx, &id, inputs);
    }
}

pub(crate) fn checks_changed(cx: &mut App) {
    let mut targets: HashMap<ScopeId, BTreeSet<On>> = HashMap::new();
    for interest in interests(cx).filter(|i| i.scope.is_local()) {
        for path in &interest.paths {
            if let WatchPath::Repo(path) = path {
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
    pub(crate) missing_excluded: HashSet<String>,
}

fn missing_excluded(w: &detached_core::settings::Workspace) -> HashSet<String> {
    w.excluded_repos
        .iter()
        .filter(|p| !Path::new(p).join(".git").exists())
        .cloned()
        .collect()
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
        Self {
            repos,
            aliases,
            missing_excluded: HashSet::new(),
        }
    }

    pub fn for_workspace(core: &AppState, id: &str, repos: Vec<RepoInfo>) -> Self {
        let missing_excluded = core
            .get_settings()
            .workspaces
            .iter()
            .find(|w| w.id == id)
            .map(missing_excluded)
            .unwrap_or_default();
        Self {
            missing_excluded,
            ..Self::new(repos)
        }
    }
}

/// Rescans the folders, where repos and worktrees come and go, then loads every status, 8 at a
/// time. Calls during a pass run one more pass after it.
pub fn rescan(cx: &mut App) {
    pass(cx, Which::All);
}

/// A rescan that loads the statuses of `which`, and of what it finds new.
fn pass(cx: &mut App, which: Which) {
    let r = cx.default_global::<Rescan>();
    r.which = r.which.max(which);
    if r.running {
        r.again = true;
        return;
    }
    r.running = true;
    crate::spawn(cx, async move |cx| {
        loop {
            let (core, listed, which, asked) = cx.update(|cx| {
                let r = cx.global_mut::<Rescan>();
                r.again = false;
                let (listed, which) = (r.listed, mem::take(&mut r.which));
                (crate::core(cx).clone(), listed, which, workspace::asked(cx))
            });
            let (found, checkouts) = cx
                .update(|cx| blocking::run(cx, move || find(&core, asked)))
                .await;
            let again = cx.update(|cx| {
                let repos = if cx.global::<Rescan>().listed == listed {
                    workspace::listed(found, cx);
                    waiting::set_checkouts(cx, checkouts);
                    if cx.has_global::<Watch>() {
                        follow(cx);
                    }
                    old_statuses(cx, which)
                } else {
                    let r = cx.global_mut::<Rescan>();
                    r.which = r.which.max(which);
                    Vec::new()
                };
                if !repos.is_empty() {
                    let r = cx.global_mut::<Rescan>();
                    r.next_status += 1;
                    let id = r.next_status;
                    let task = crate::spawn(cx, async move |cx| {
                        futures::stream::iter(repos)
                            .map(|(scope, repo)| cx.update(|cx| status_in(cx, &scope, &repo)))
                            .buffer_unordered(8)
                            .collect::<Vec<()>>()
                            .await;
                        cx.update(|cx| {
                            let r = cx.global_mut::<Rescan>();
                            r.statuses.retain(|(k, _)| *k != id);
                        });
                    });
                    cx.global_mut::<Rescan>().statuses.push((id, task));
                }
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

/// Reads every workspace of this computer.
fn find(core: &AppState, asked: Vec<Asked>) -> (Listed, waiting::Checkouts) {
    _ = api::assign_ids(core);
    let all = api::get_settings(core).workspaces;
    let mut lists = Vec::with_capacity(all.len());
    let mut linked = detached_core::sessions::LinkedTrees::new();
    for w in &all {
        let (repos, trees) = core.list_repos_with_linked(&w.id);
        linked.extend(trees);
        lists.push(RepoList {
            missing_excluded: missing_excluded(w),
            ..RepoList::new(repos)
        });
    }
    let inputs: Vec<(&str, &[RepoInfo])> = all
        .iter()
        .zip(&lists)
        .map(|(w, list)| (w.id.as_str(), list.repos.as_slice()))
        .collect();
    let per_ws = match detached_core::sessions::list_all(core, &inputs, &linked) {
        Ok(v) => v,
        Err(e) => {
            let msg = e.to_string();
            (0..all.len())
                .map(|_| Err(detached_core::error::Error::Other(msg.clone())))
                .collect()
        }
    };
    let mut checkouts = Vec::new();
    let mut workspaces = Vec::new();
    for ((w, list), sessions) in all.iter().zip(lists).zip(per_ws) {
        let sets = sessions.as_ref().map_or(&[][..], |s| &s.sets);
        checkouts.extend(waiting::checkouts(&w.id, &list, sets));
        let sessions = sessions.map_err(|error| FileProblem {
            file: core.data_dir.join("workspaces"),
            error: error.to_string(),
            backup: None,
        });
        workspaces.push((w.id.clone(), list, sessions));
    }
    mark_held(&mut workspaces);
    let windows = workspace::pick(&all, asked);
    (
        Listed {
            windows,
            workspaces,
        },
        checkouts,
    )
}

/// Marks the worktrees that a mission of another workspace has.
fn mark_held(workspaces: &mut [Found]) {
    let has = |(id, _, sessions): &Found| {
        let sets = sessions.as_ref().map_or(&[][..], |s| &s.sets);
        let members = sets.iter().flat_map(|s| &s.members);
        let paths = members.filter(|m| m.claims_path()).map(|m| m.path.clone());
        paths.map(|path| (path, id.clone())).collect::<Vec<_>>()
    };
    let of: HashMap<_, _> = workspaces.iter().flat_map(has).collect();
    for (id, list, _) in workspaces {
        for repo in list.repos.iter_mut().filter(|r| r.worktree_of.is_some()) {
            repo.held |= of.get(&repo.path).is_some_and(|other| other != id);
        }
    }
}

/// The statuses that a pass for `which` loads.
fn old_statuses(cx: &App, which: Which) -> Vec<(ScopeId, String)> {
    let away = cx.try_global::<Away>().map_or(0, |a| a.0);
    let loaded = cx.try_global::<Loaded>().map(|l| &l.0);
    let w = Workspace::get(cx);
    let scopes = local_scopes(cx);
    let mut seen = HashSet::new();
    let mut repos = Vec::new();
    let mut push = |scope: &ScopeId, path: &str| {
        let key: StatusKey = (scope.clone(), w.path_key_in(scope, path).to_owned());
        let wanted = match (which, loaded.and_then(|l| l.get(&key))) {
            (Which::All, _) | (_, None) => true,
            (Which::Old, Some(n)) => *n < away,
            (Which::Unseen, Some(n)) => {
                *n < away && (on_screen(cx, scope, path) || !watched(cx, &key.1))
            }
        };
        if wanted && seen.insert(key) {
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
}

fn on_screen(cx: &App, scope: &ScopeId, path: &str) -> bool {
    Workspace::all(cx).any(|w| {
        let mission = w.session_id() != detached_core::sessions::MAIN && w.scope_id() == scope;
        mission && w.session_repos().iter().any(|r| r.path == path)
    })
}

/// The repos a settings change of workspace `ws` returned: they are listed at once when a window has
/// it, then rescanned.
pub fn listed(cx: &mut App, ws: Option<String>, list: RepoList) {
    let mut all = Workspace::entities(cx).into_iter();
    if let Some(w) = all.find(|w| w.read(cx).view(cx).wanted() == ws) {
        cx.default_global::<Rescan>().listed += 1;
        let scope = ScopeId::local(ws.clone().unwrap_or_default());
        workspace::list(&scope, list, None, cx);
        w.update(cx, |w, cx| w.listed(ws.clone(), ws, cx));
    }
    rescan(cx);
}

/// A switch: a listing already on its way is for the workspace left, so it is dropped.
pub(crate) fn relist(cx: &mut App) {
    let r = cx.default_global::<Rescan>();
    r.listed += 1;
    r.statuses.clear();
    rescan(cx);
}

/// Whether a rescan runs.
pub fn rescanning(cx: &App) -> bool {
    cx.try_global::<Rescan>()
        .is_some_and(|r| r.running || !r.statuses.is_empty())
}

/// The window came forward: the folders are rescanned with the statuses loaded before the window
/// last lost focus or while it was away, after a short absence only those the watcher may have
/// missed; a resource older than its policy allows reloads, and the watcher reads the excludes
/// again, rearming after a long absence to bring back a watch the OS dropped.
pub fn activated(cx: &mut App) {
    let now = cx.background_executor().now();
    let since = cx.default_global::<Away>().1.take();
    cx.default_global::<Activations>();
    cx.update_global::<Activations, _>(|a, _| a.0 += 1);
    let long = since.is_some_and(|since| now - since >= SHORT);
    pass(cx, if long { Which::Old } else { Which::Unseen });
    resource::input(cx, Input::Activated);
    if cx.has_global::<Watch>() {
        let watch = cx.global_mut::<Watch>();
        watch.refresh = true;
        watch.rearm |= long;
        follow(cx);
    }
}

#[derive(Default)]
struct Activations(u64);

impl Global for Activations {}

/// Calls `f` each time the window comes forward, for app-level observers.
pub fn on_activated_app(cx: &mut App, f: impl Fn(&mut App) + 'static) -> Subscription {
    cx.default_global::<Activations>();
    cx.observe_global::<Activations>(f)
}

/// The window lost focus: what changes until it comes back may escape the watcher.
pub fn deactivated(cx: &mut App) {
    let now = cx.background_executor().now();
    let away = cx.default_global::<Away>();
    away.0 += 1;
    away.1.get_or_insert(now);
}

/// Whether the window shows: polls tick only while it does.
pub fn set_visible(cx: &mut App, visible: bool) {
    cx.set_global(Visible(visible));
}

pub(crate) fn visible(cx: &App) -> bool {
    cx.try_global::<Visible>().is_none_or(|v| v.0)
}

#[cfg(test)]
mod tests;
