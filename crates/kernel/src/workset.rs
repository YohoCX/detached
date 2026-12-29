use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use detached_core::api::SessionBase;
use detached_core::sessions::{Beginning, Member, Overlap, Planned, Workset};
use gpui::{App, AsyncApp, Entity, Global, Task};
use serde::{Deserialize, Serialize};

use crate::activity::{Activity, Op};
use crate::calls::{Scope, ScopeId};
use crate::council::live;
use crate::resource::{self, On, Policy, Resource};
use crate::session::{self, Session, State};
use crate::workspace::Workspace;

pub mod acceptance;
pub mod agents;
pub mod assembly;
pub mod load;
pub mod requests;
pub mod tasks;

/// A stopped agent has its own deadline; past this one the work that is left is named instead.
const STOP_LIMIT: Duration = Duration::from_secs(30);

fn overlap_targets(
    cx: &App,
    scope: &ScopeId,
    session: &str,
) -> (BTreeSet<String>, BTreeSet<String>, bool) {
    let w = Workspace::get(cx);
    let Some(current) = w
        .sessions_in(scope)
        .iter()
        .find(|set| set.id == session && set.visible())
    else {
        return Default::default();
    };
    let mut repo_keys = HashSet::new();
    let mut repos = BTreeSet::new();
    let mut checkouts = BTreeSet::new();
    for m in current
        .members
        .iter()
        .filter(|m| m.claims_path() && m.state.usable())
    {
        repo_keys.insert(w.path_key_in(scope, &m.repo));
        repos.insert(m.repo.clone());
        checkouts.insert(m.path.clone());
    }
    if repo_keys.is_empty() {
        return Default::default();
    }
    let mut has_peers = false;
    let mut add_peers = |other_scope: &ScopeId, other: &Workset| {
        if other.id == session || !other.visible() {
            return;
        }
        for m in other
            .members
            .iter()
            .filter(|m| m.claims_path() && m.state.usable())
        {
            if repo_keys.contains(w.path_key_in(other_scope, &m.repo)) {
                has_peers = true;
                checkouts.insert(m.path.clone());
            }
        }
    };
    for (other_scope, other) in w.sessions_on(scope) {
        add_peers(other_scope, other);
    }
    (repos, checkouts, has_peers)
}

pub fn overlaps(cx: &mut App, session: &str) -> Entity<Resource<Vec<Overlap>>> {
    let scope = Workspace::get(cx).scope().clone();
    let (repos, checkouts, has_peers) = overlap_targets(cx, scope.id(), session);
    let mut key = format!("session-overlaps\0{session}");
    for path in &checkouts {
        key.push('\0');
        key.push_str(path);
    }
    if let Some(existing) = resource::find_named(cx, scope.id(), &key) {
        return existing;
    }
    let solo_local = scope.id().is_local() && !has_peers;
    let on = if solo_local {
        vec![]
    } else {
        checkouts
            .into_iter()
            .flat_map(|p| [On::Status, On::Head, On::Refs, On::Fetched].map(|on| on(p.clone())))
            .chain(
                repos
                    .into_iter()
                    .flat_map(|p| [On::Refs, On::Fetched, On::Head].map(|on| on(p.clone()))),
            )
            .collect()
    };
    let fresh_for = (!scope.id().is_local()).then_some(Duration::from_secs(30));
    let session = session.to_owned();
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for,
            poll: None,
        },
        on,
        move |scope, cx| {
            if solo_local {
                return Task::ready(Ok(vec![]));
            }
            let repos = Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .find(|set| set.id == session && set.visible())
                .into_iter()
                .flat_map(|set| &set.members)
                .filter(|m| m.state.usable())
                .map(|m| m.repo.clone())
                .collect();
            scope.workset_overlaps(cx, session.clone(), repos)
        },
    )
}

fn base_key(member: &Member) -> String {
    format!(
        "session-base\0{}\0{}\0{:?}",
        member.repo,
        member.path,
        member.base_ref()
    )
}

pub fn has_commits_ahead(cx: &App, member: &Member) -> bool {
    let scope = Workspace::get(cx).scope();
    resource::find_named::<SessionBase>(cx, scope.id(), &base_key(member)).is_some_and(|r| {
        let r = r.read(cx);
        r.error.is_none()
            && r.value
                .as_ref()
                .and_then(|b| b.comparison.as_ref().ok())
                .is_some_and(|b| b.ahead > 0)
    })
}

/// What a mission would start with, read again as its repositories move.
pub fn planned(cx: &mut App, scope: Scope, start: &Beginning) -> Entity<Resource<Planned>> {
    let on = (start.repos.iter())
        .flat_map(|repo| [On::Head, On::Refs, On::ProcessDefinitions].map(|on| on(repo.clone())));
    let policy = Policy {
        fresh_for: Some(Duration::from_secs(30)),
        poll: None,
    };
    let (key, on, start) = (format!("plan\0{start:?}"), on.collect(), start.clone());
    resource::named_for_view(cx, scope, key, policy, on, move |scope, cx| {
        scope.plan_beginning(cx, start.clone())
    })
}

pub fn compare_base(cx: &mut App, member: &Member) -> Entity<Resource<SessionBase>> {
    let scope = Workspace::get(cx).scope().clone();
    let key = base_key(member);
    let member = member.clone();
    let path = || member.path.clone();
    let mut on = vec![
        On::Changed(path()),
        On::Changed(member.repo.clone()),
        On::Fetched(member.repo.clone()),
    ];
    // A commit in one mission leaves the others alone.
    match member.target_refs().filter(|_| scope.id().is_local()) {
        Some(refs) => {
            let refs = refs.map(Some).into_iter().chain([None]);
            on.extend(refs.map(|name| On::Ref(path(), name)));
        }
        None => on.push(On::Refs(path())),
    }
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        on,
        move |scope, cx| scope.compare_workset_base(cx, member.clone()),
    )
}

#[derive(Clone, Serialize, Deserialize)]
pub enum Change {
    Provision(Option<String>),
    Remove {
        force: bool,
        drop_member: bool,
        expected: Vec<Member>,
    },
}

pub(crate) fn publish(scope: &ScopeId, set: Option<&Workset>, cx: &mut App) {
    if let Some(set) = set.filter(|s| !s.draft) {
        Workspace::global(cx).update(cx, |w, cx| {
            w.session_saved(&scope.workspace, set.clone(), false, cx)
        });
        if scope.is_local() && set.archived.is_none() {
            session::plan::look(cx, (scope.workspace.clone(), set.id.clone()));
        }
    }
    crate::invalidate::rescan(cx);
}

/// Names the command that runs in a terminal of these folders.
struct ShellBlocker(fn(&[&str], &App) -> Option<String>);

impl Global for ShellBlocker {}

pub fn register_shell_blocker(cx: &mut App, find: fn(&[&str], &App) -> Option<String>) {
    cx.set_global(ShellBlocker(find));
}

/// Work that does not hold a mission back.
#[derive(Clone, Copy, PartialEq)]
pub enum Except {
    Nothing,
    /// The turn that asks.
    Turn(gpui::EntityId),
    /// The mission's own agents, which Archive and Delete stop.
    Agents,
    /// The processes too, which Finish stops.
    Finish,
}

pub fn blocker(
    scope: &ScopeId,
    set: &Workset,
    repos: Option<&[String]>,
    except: Except,
    cx: &App,
) -> Option<String> {
    let members = (set.members.iter()).filter(|m| repos.is_none_or(|r| r.contains(&m.repo)));
    let paths: Vec<_> = members.clone().map(|m| m.path.as_str()).collect();
    let whole = repos.is_none().then_some(set.id.as_str());
    works_in(scope, &paths, whole, except, cx).or_else(|| {
        let mains: Vec<_> = members.map(|m| m.repo.as_str()).collect();
        op_in(scope, &mains, cx)
    })
}

/// What still works in the folder `path`.
pub fn blocker_in(scope: &ScopeId, path: &str, cx: &App) -> Option<String> {
    works_in(scope, &[path], None, Except::Nothing, cx)
}

fn op_in(scope: &ScopeId, paths: &[&str], cx: &App) -> Option<String> {
    let activity = Activity::global(cx).read(cx);
    let hit = |op: &&Op| paths.contains(&op.repo.as_str());
    let op = match scope.is_local() {
        true => activity.ops.iter().find(hit),
        false => activity.ops_in(scope).find(hit),
    }?;
    Some(format!("{} is running.", op.label))
}

/// What works in `paths`, or in a chat of the mission `whole` wherever that is.
fn works_in(
    scope: &ScopeId,
    paths: &[&str],
    whole: Option<&str>,
    except: Except,
    cx: &App,
) -> Option<String> {
    let ended_first = matches!(except, Except::Agents | Except::Finish);
    for chat in session::all(cx) {
        let exempt = except == Except::Turn(chat.entity_id());
        let owns = whole.is_some_and(|id| owned(&chat, scope, id, cx));
        if owns && ended_first {
            continue;
        }
        let chat = chat.read(cx);
        let doing = if !exempt && chat.busy() {
            "is working"
        } else if !chat.tasks.is_empty() {
            "has a background task running"
        } else {
            continue;
        };
        let beside = chat.workspace().machine == scope.machine;
        let here = |p: &String| paths.contains(&p.as_str());
        if owns || (beside && chat.repos(cx).iter().any(here)) {
            return Some(format!(
                "{} {doing} in {}.",
                chat.spec.provider.name,
                chat.items
                    .iter()
                    .find_map(session::Item::asked)
                    .and_then(|text| text.lines().next())
                    .unwrap_or("a chat")
            ));
        }
    }
    let council = live::all_in(scope, cx).into_iter().find(|c| {
        let c = c.read(cx);
        running(&c.phase) && paths.contains(&c.repo.as_str())
    });
    if let Some(council) = council {
        let c = council.read(cx);
        return Some(format!(
            "the Council {} runs in {}; stop it first.",
            c.title(),
            c.repo
        ));
    }
    let homes = whole.is_none().then_some(paths);
    if !ended_first && let Some(task) = session::plan::at_work(cx, whole.unwrap_or_default(), homes)
    {
        return Some(format!(
            "a worker is on the task \"{task}\"; stop it first."
        ));
    }
    for path in paths.iter().filter(|_| except != Except::Finish) {
        for process in crate::proc::runs_in(cx, scope, path) {
            let p = process.read(cx);
            if p.running() {
                return Some(format!("{} is running.", p.name));
            }
        }
    }
    // Another machine has folders of the same path and looks at its shells itself.
    let command = if scope.is_local() {
        let find = cx.try_global::<ShellBlocker>();
        find.and_then(|find| (find.0)(paths, cx))
            .or_else(|| crate::pty::Ptys::get(cx).at_work_in(paths, whole))
    } else {
        crate::pty::told_in(scope, paths, whole, cx)
    };
    if let Some(command) = command {
        return Some(format!("{command} is running in the terminal."));
    }
    op_in(scope, paths, cx)
}

fn owned(session: &Entity<Session>, scope: &ScopeId, id: &str, cx: &App) -> bool {
    let who = &session.read(cx).who;
    let mission =
        (who.workset.as_ref()).is_some_and(|(ws, set)| *ws == scope.workspace && set == id);
    mission && who.council.is_none()
}

/// Stops the mission's agents and tasks and waits until they end.
pub(crate) async fn stop_agents(scope: &ScopeId, id: &str, cx: &mut AsyncApp) {
    stop_beside(None, scope, id, cx).await;
}

/// `stop_agents`, but `me` goes on.
async fn stop_beside(me: Option<&Entity<Session>>, scope: &ScopeId, id: &str, cx: &mut AsyncApp) {
    let agents = cx.update(|cx| {
        session::plan::halt_mission(cx, id);
        let agents = session::all(cx).filter(|s| Some(s) != me && owned(s, scope, id, cx));
        agents.collect()
    });
    end_agents(agents, cx).await;
    until(cx, |cx| session::plan::at_work(cx, id, None).is_none()).await;
}

/// Stops all that `me` ends with its mission and waits until it ended; its own background commands
/// first, as nothing else needs to stop where one of them cannot.
pub(crate) async fn stop_for(
    me: &Entity<Session>,
    scope: &ScopeId,
    set: &Workset,
    cx: &mut AsyncApp,
) {
    cx.update(|cx| {
        let s = me.read(cx);
        s.tasks.iter().for_each(|task| s.stop_task(&task.id));
    });
    let idle = |cx: &App| me.read(cx).tasks.is_empty();
    until(cx, |cx| idle(cx) || !me.read(cx).can_stop_tasks()).await;
    if !cx.update(|cx| idle(cx)) {
        return;
    }
    let runs: Vec<_> = cx.update(|cx| {
        let runs = (set.members.iter()).flat_map(|m| crate::proc::runs_in(cx, scope, &m.path));
        let runs: Vec<_> = runs.collect();
        let stop = |p: Entity<crate::proc::Proc>| {
            let (repo, name) = p.read_with(cx, |p, _| (p.repo.clone(), p.name.clone()));
            crate::proc::stop(cx, &repo, &name, false)
        };
        runs.into_iter().map(stop).collect()
    });
    stop_beside(Some(me), scope, &set.id, cx).await;
    futures::future::join_all(runs).await;
}

/// Stops `agents`, with the tasks they lead, and waits until they end.
pub(crate) async fn end_agents(mut agents: Vec<Entity<Session>>, cx: &mut AsyncApp) {
    let ended = |s: &Entity<Session>, cx: &App| matches!(s.read(cx).state, State::Ended(_));
    cx.update(|cx| {
        agents.retain(|s| !ended(s, cx));
        for agent in &agents {
            crate::inbox::stop_for_finish(cx, agent);
        }
    });
    until(cx, |cx| agents.iter().all(|s| ended(s, cx))).await;
}

async fn until(cx: &mut AsyncApp, stopped: impl Fn(&App) -> bool) {
    let limit = cx.background_executor().now() + STOP_LIMIT;
    while !cx.update(|cx| stopped(cx)) && cx.background_executor().now() < limit {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    }
}

fn running(phase: &live::Phase) -> bool {
    matches!(
        phase,
        live::Phase::Preparing | live::Phase::Running | live::Phase::Ending
    )
}

pub fn running_work(cx: &App) -> Vec<String> {
    running_work_in(None, cx)
}

pub fn running_work_in(scope: Option<&ScopeId>, cx: &App) -> Vec<String> {
    let w = Workspace::get(cx);
    let matches = |id: &ScopeId| scope.map_or_else(|| id.is_local(), |target| id == target);
    let mut out: Vec<_> = session::all(cx)
        .map(|s| s.read(cx))
        .filter(|s| s.is_worker() && matches(s.workspace()) && !s.quiet())
        .map(|s| {
            format!(
                "{} · {} worker",
                w.name_of_in(s.workspace(), &s.spec.repo),
                s.spec.provider.name
            )
        })
        .collect();
    for council in live::owners(cx) {
        let c = council.read(cx);
        if matches(c.scope()) && running(&c.phase) {
            out.push(format!(
                "{} · Council: {}",
                w.name_of_in(c.scope(), &c.repo),
                c.title()
            ));
        }
    }
    if scope.is_none() {
        out.extend(session::plan::titles(cx).map(|title| format!("task · {title}")));
    }
    out
}

#[cfg(test)]
mod tests;
