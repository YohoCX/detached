//! The one place that decides what is stale: a job's end or a write, the rescan, window activation,
//! time and the watcher.

use std::collections::{HashMap, HashSet};
use std::mem;
use std::sync::Arc;

use detached_core::api;
use detached_core::settings::FileProblem;
use detached_core::types::RepoInfo;
use detached_core::watch::{Batch, Watcher};
use futures::StreamExt;
use futures::channel::{mpsc, oneshot};
use gpui::{App, BorrowAppContext, Context, Global, Subscription, Task};

use crate::activity::{Activity, Level, Notice, OpEnded};
use crate::blocking;
use crate::calls::ScopeId;
use crate::repo::Repo;
use crate::resource::{self, Input, On};
use crate::waiting;
use crate::workspace::{Workspace, pick};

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
        status_in(cx, &e.scope, &e.repo).detach()
    })
    .detach();
}

/// Invalidates a local checkout after a local write.
pub fn status(cx: &mut App, repo: &str) -> Task<()> {
    let scope = Workspace::get(cx).local_id().clone();
    status_in(cx, &scope, repo)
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
        let repo = repo.to_string();
        cx.spawn(async move |cx| {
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
pub(crate) fn status_loaded(cx: &mut App, repo: &str, moved: bool) {
    resource::input(cx, Input::On(On::Status(repo.into())));
    if moved {
        resource::input(cx, Input::Reset(On::Head(repo.into())));
    }
}

pub(crate) fn fetched(cx: &mut App, scope: &ScopeId, repo: &str) {
    status_in(cx, scope, repo).detach();
    resource::input(cx, Input::On(On::Fetched(repo.into())));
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
    cx.spawn(async move |cx| {
        loop {
            let (core, listed, all, asked) = cx.update(|cx| {
                let r = cx.global_mut::<Rescan>();
                r.again = false;
                let (listed, all) = (r.listed, mem::take(&mut r.all));
                let asked = Workspace::get(cx).wanted();
                (crate::core(cx).clone(), listed, all, asked)
            });
            let want = asked.clone();
            let (id, list, sessions, checkouts) = cx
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
                            }
                        }
                        (id, list, sessions, checkouts)
                    })
                })
                .await;
            let (scope, repos) = cx.update(|cx| {
                let workspace = Workspace::global(cx);
                if cx.global::<Rescan>().listed == listed {
                    waiting::set_checkouts(cx, checkouts);
                    workspace.update(cx, |w, cx| w.listed(asked, id, list, sessions, cx));
                    if cx.has_global::<Watch>() {
                        follow(cx);
                    }
                }
                let away = cx.try_global::<Away>().map_or(0, |a| a.0);
                let loaded = cx.try_global::<Loaded>().map(|l| &l.0);
                let w = workspace.read(cx);
                let scope = w.local_id();
                let stale = w.listed_repos_in(scope).filter(|r| {
                    all || loaded
                        .and_then(|l| l.get(&(scope.clone(), w.path_key_in(scope, &r.path).into())))
                        .is_none_or(|n| *n < away)
                });
                (scope.clone(), stale.map(|r| r.path.clone()).collect::<Vec<_>>())
            });
            futures::stream::iter(repos)
                .map(|repo| cx.update(|cx| status_in(cx, &scope, &repo)))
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
        cx.global_mut::<Watch>().applied = None;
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

type Watched = (Vec<RepoInfo>, Vec<String>);

struct Watch {
    watcher: Arc<Watcher>,
    /// The repositories and active worktrees applied to the watcher.
    applied: Option<Watched>,
    busy: bool,
    errors: HashSet<String>,
    _workspace: Subscription,
}

impl Global for Watch {}

/// Starts the watcher on the workspace's repositories and active worktrees. Without it,
/// statuses refresh on activation alone.
pub fn watch(cx: &mut App) {
    let (tx, mut rx) = mpsc::unbounded();
    let watcher = match Watcher::new(move |b| _ = tx.unbounded_send(b)) {
        Ok(watcher) => watcher,
        Err(e) => return watch_notice(e.to_string(), cx),
    };
    let workspace = cx.observe(&Workspace::global(cx), |_, cx| follow(cx));
    cx.set_global(Watch {
        watcher: Arc::new(watcher),
        applied: None,
        busy: false,
        errors: HashSet::new(),
        _workspace: workspace,
    });
    follow(cx);
    cx.spawn(async move |cx| {
        while let Some(b) = rx.next().await {
            cx.update(|cx| changed(cx, b));
        }
    })
    .detach();
}

/// Whether the watcher watches the workspace as it is now.
pub fn watching(cx: &App) -> bool {
    let w = Workspace::get(cx);
    cx.try_global::<Watch>().is_some_and(|watch| {
        let applied = watch.applied.as_ref();
        !watch.busy
            && applied.is_some_and(|(repos, paths)| {
                repos.iter().eq(watch_repos(cx)) && *paths == worktrees(w)
            })
    })
}

fn worktrees(work: &Workspace) -> Vec<String> {
    work.local_session_repos()
        .iter()
        .map(|r| r.path.clone())
        .collect()
}

fn watch_repos(cx: &App) -> impl Iterator<Item = &RepoInfo> {
    let mut seen = HashSet::new();
    let w = Workspace::get(cx);
    w.listed_repos_in(w.local_id())
        .chain(waiting::repos(cx))
        .filter(move |&r| seen.insert(r.path.as_str()))
}

/// Sets the watcher to the workspace, one set at a time, the last one to what it is by then.
fn follow(cx: &mut App) {
    let w = Workspace::get(cx);
    let want = (watch_repos(cx).cloned().collect(), worktrees(w));
    let watch = cx.global_mut::<Watch>();
    if watch.busy || watch.applied.as_ref() == Some(&want) {
        return;
    }
    watch.busy = true;
    let (watcher, (repos, paths)) = (watch.watcher.clone(), want.clone());
    let set = blocking::run(cx, move || watcher.set(&repos, &paths));
    cx.spawn(async move |cx| {
        set.await;
        cx.update(|cx| {
            let watch = cx.global_mut::<Watch>();
            watch.busy = false;
            let before = watch.applied.replace(want.clone());
            if watching(cx) {
                for path in &want.1 {
                    if before
                        .as_ref()
                        .is_none_or(|(_, paths)| !paths.contains(path))
                    {
                        status(cx, path).detach();
                    }
                }
            }
            follow(cx);
        });
    })
    .detach();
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
    for repo in &b.repos {
        status(cx, repo).detach();
    }
    for repo in &b.refs {
        resource::input(cx, Input::On(On::Refs(repo.clone())));
        let scope = Workspace::get(cx).local_id().clone();
        Repo::update_in(cx, &scope, repo, |r, cx| {
            if r.branch_names.is_some() {
                r.load_branch_names(cx);
            }
        });
    }
}

fn watch_notice(body: String, cx: &mut App) {
    let notice = Notice {
        level: Level::Warn,
        title: "File watching is incomplete".into(),
        body: Some(body),
        ..Notice::default()
    };
    Activity::global(cx).update(cx, |a, cx| a.notify(notice, cx));
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;
    use crate::wait_until;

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
}
