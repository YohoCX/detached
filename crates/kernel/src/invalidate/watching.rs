//! The files and repositories the watcher follows, and what it tells.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use detached_core::types::RepoInfo;
use detached_core::watch::{Batch, Watcher};
use futures::StreamExt;
use futures::channel::mpsc;
use gpui::{App, Global, Subscription};

use super::{
    Interests, StatusKey, WatchPath, interests, mr_remote, publish, refs_moved, status_in,
};
use crate::activity::{Level, Notice};
use crate::blocking;
use crate::calls::ScopeId;
use crate::resource::On;
use crate::waiting;
use crate::workspace::{self, ProjectionChanged, View, Workspace};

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
pub(super) struct Watched {
    repos: BTreeMap<String, RepoInfo>,
    pub(super) targets: HashMap<String, HashSet<StatusKey>>,
    pub(super) worktrees: BTreeSet<String>,
    files: BTreeMap<String, HashSet<ScopeId>>,
    dirs: BTreeSet<String>,
}

impl Watched {
    pub(super) fn new(cx: &App) -> Self {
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
        let locals: HashSet<_> = Workspace::all(cx).map(View::local_id).collect();
        for local in &locals {
            for info in w.listed_repos_in(local) {
                repo(local, info, false);
            }
        }
        for (scope, info) in waiting::watched_repos(cx) {
            repo(scope, info, false);
        }
        for local in locals {
            for info in w.session_repos_in(local) {
                repo(local, info, true);
            }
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
                                held: false,
                            });
                        repo(&entry.scope, &info, entry.trees.contains(path));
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

pub(super) struct Watch {
    watcher: Arc<Watcher>,
    pub(super) applied: Option<Watched>,
    pub(super) refresh: bool,
    pub(super) rearm: bool,
    busy: bool,
    errors: HashSet<String>,
    skipped: BTreeSet<String>,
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
    let workspace = workspace::observe_all(cx, follow);
    let projection = cx.subscribe(&Workspace::sources(cx), |_, event, cx| {
        if matches!(event, ProjectionChanged::Listing(_)) {
            follow(cx);
        }
    });
    let interests = cx.observe_global::<Interests>(follow);
    cx.default_global::<crate::plugins::DevDirs>();
    let dev_dirs = cx.observe_global::<crate::plugins::DevDirs>(follow);
    cx.set_global(Watch {
        watcher: Arc::new(watcher),
        applied: None,
        refresh: false,
        rearm: false,
        busy: false,
        errors: HashSet::new(),
        skipped: BTreeSet::new(),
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
        !watch.busy
            && !watch.refresh
            && !watch.rearm
            && watch.applied.as_ref() == Some(&Watched::new(cx))
    })
}

pub(super) fn follow(cx: &mut App) {
    let want = Watched::new(cx);
    let watch = cx.global_mut::<Watch>();
    if watch.busy {
        return;
    }
    if watch.applied.is_none() && want == Watched::default() {
        watch.applied = Some(want);
        watch.refresh = false;
        watch.rearm = false;
        watches_ready(cx);
        return;
    }
    if !watch.refresh && !watch.rearm && watch.applied.as_ref() == Some(&want) {
        watches_ready(cx);
        return;
    }
    let rearm = std::mem::take(&mut watch.rearm);
    watch.refresh = false;
    watch.busy = true;
    let watcher = watch.watcher.clone();
    let armed = super::status_seq(cx);
    let repos: Vec<_> = want.repos.values().cloned().collect();
    let paths: Vec<_> = want.worktrees.iter().cloned().collect();
    let files = want.files.keys().cloned().collect();
    let dirs = want.dirs.clone();
    let set = blocking::run(cx, move || {
        if rearm {
            watcher.rearm(&repos, &paths, &files, &dirs);
        } else {
            watcher.set_all(&repos, &paths, &files, &dirs);
        }
        watcher.skipped()
    });
    crate::spawn(cx, async move |cx| {
        let skipped = set.await;
        cx.update(|cx| {
            let current = Watched::new(cx);
            let watch = cx.global_mut::<Watch>();
            (watch.busy, watch.skipped) = (false, skipped);
            let before = watch.applied.replace(want.clone());
            // What changed before it was watched is read now, unless a load already began after arming.
            for path in want.worktrees.intersection(&current.worktrees) {
                for target @ (scope, repo) in
                    want.targets[path].intersection(&current.targets[path])
                {
                    if before.as_ref().is_none_or(|b| {
                        !b.worktrees.contains(path) || !b.targets[path].contains(target)
                    }) && !super::status_started_since(cx, scope, path, armed)
                    {
                        status_in(cx, scope, repo).detach();
                    }
                }
            }
            let new = match &before {
                Some(before) => want.dirs.difference(&before.dirs).cloned().collect(),
                None => want.dirs.clone(),
            };
            dirs_changed(&new, cx);
            for (path, scopes) in &want.files {
                let Some(now) = current.files.get(path) else {
                    continue;
                };
                for scope in scopes.intersection(now) {
                    if before
                        .as_ref()
                        .and_then(|b| b.files.get(path))
                        .is_none_or(|scopes| !scopes.contains(scope))
                    {
                        publish(cx, scope, [On::File(path.clone())].into());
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

pub(super) fn changed(cx: &mut App, b: Batch) {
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
    if !b.gone.is_empty() {
        super::rescan(cx);
    }
    let want = Watched::new(cx);
    let targets = |path| want.targets.get(path).into_iter().flatten();
    for (scope, repo) in b.repos.iter().flat_map(targets) {
        status_in(cx, scope, repo).detach();
    }
    for (path, moved) in &b.refs {
        for (scope, repo) in targets(path) {
            refs_moved(cx, scope, repo, moved);
        }
    }
    for (_, repo) in b.remotes.iter().flat_map(targets) {
        mr_remote(cx, repo.clone());
    }
    for path in b.files {
        if let Some(scopes) = want.files.get(&path) {
            for scope in scopes {
                publish(cx, scope, [On::File(path.clone())].into());
            }
        }
    }
    if !b.dirs.is_empty() {
        dirs_changed(&b.dirs, cx);
        if !crate::plugins::dev_dirs(cx).is_disjoint(&b.dirs) {
            crate::plugins::dev_changed(cx, b.dirs);
        }
    }
}

fn dirs_changed(dirs: &BTreeSet<String>, cx: &mut App) {
    let all = cx.try_global::<DirWatchers>().into_iter();
    let of = all.flat_map(|w| &w.0).filter(|(dir, _)| dirs.contains(dir));
    let callbacks: Vec<_> = of.map(|(_, f)| f.clone()).collect();
    for f in callbacks {
        f(cx);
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

/// Whether every file of the checkout is watched, by a watcher that never failed.
pub(super) fn watched(cx: &App, path: &str) -> bool {
    cx.try_global::<Watch>().is_some_and(|w| {
        let applied = w.applied.as_ref().map(|a| &a.worktrees);
        w.errors.is_empty()
            && !w.skipped.contains(path)
            && applied.is_some_and(|all| all.contains(path))
    })
}
