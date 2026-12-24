use std::collections::{BTreeSet, HashSet};
use std::time::Duration;

use detached_core::api::SessionBase;
use detached_core::host::{Act, WorkAct};
use detached_core::sessions::mission::Mission;
use detached_core::sessions::{Member, Overlap, Workset};
use detached_core::types::CommitSummary;
use gpui::{App, Entity, Global};
use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::calls::{Scope, ScopeId};
use crate::council::live;
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;

pub mod acceptance;
pub mod assembly;
pub mod tasks;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MissionStage {
    #[default]
    Draft,
    Awaiting,
    Approved(u64),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AssignmentKind {
    Worker,
    Loop { steps: usize },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Assignment {
    pub kind: AssignmentKind,
    pub title: String,
    pub repo: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MissionView {
    pub stage: MissionStage,
    pub goal: String,
    pub planned: Vec<Assignment>,
}

impl MissionView {
    pub fn from_mission(mission: &Mission, launched: &[Act]) -> Self {
        let stage = if mission.approved() {
            MissionStage::Approved(mission.revision)
        } else if mission.revision > 0 && mission.readiness().is_ok() {
            MissionStage::Awaiting
        } else {
            MissionStage::Draft
        };
        let planned = if mission.approved() {
            let mut worker_launched = vec![false; mission.brief.workers.len()];
            let mut unmatched_workers = vec![];
            let mut loop_launched = vec![false; mission.brief.loops.len()];
            let same_worker = |a: &WorkAct, b: &WorkAct| {
                a.brief == b.brief
                    && a.scope == b.scope
                    && a.agent == b.agent
                    && a.plugins == b.plugins
            };
            for act in launched {
                match act {
                    Act::Work(work) => {
                        if let Some((i, _)) =
                            mission.brief.workers.iter().enumerate().find(|(i, w)| {
                                !worker_launched[*i] && same_worker(w, work) && w.repo == work.repo
                            })
                        {
                            worker_launched[i] = true;
                        } else {
                            unmatched_workers.push(work);
                        }
                    }
                    Act::Loop(plan) => {
                        if let Some((i, _)) =
                            mission.brief.loops.iter().enumerate().find(|(i, p)| {
                                !loop_launched[*i]
                                    && p.repo == plan.repo
                                    && p.branch == plan.branch
                                    && p.steps == plan.steps
                                    && p.budget == plan.budget
                                    && p.agent == plan.agent
                                    && p.plugins == plan.plugins
                            })
                        {
                            loop_launched[i] = true;
                        }
                    }
                    _ => {}
                }
            }
            for work in unmatched_workers {
                if let Some((i, _)) =
                    mission.brief.workers.iter().enumerate().find(|(i, w)| {
                        !worker_launched[*i] && same_worker(w, work) && w.repo.is_none()
                    })
                {
                    worker_launched[i] = true;
                }
            }
            mission
                .brief
                .workers
                .iter()
                .enumerate()
                .filter(|(i, _)| !worker_launched[*i])
                .map(|(_, w)| Assignment {
                    kind: AssignmentKind::Worker,
                    title: w.brief.clone(),
                    repo: w.repo.clone(),
                })
                .chain(
                    mission
                        .brief
                        .loops
                        .iter()
                        .enumerate()
                        .filter(|(i, _)| !loop_launched[*i])
                        .map(|(_, p)| Assignment {
                            kind: AssignmentKind::Loop {
                                steps: p.steps.len(),
                            },
                            title: p
                                .steps
                                .first()
                                .map(|s| s.item.clone())
                                .unwrap_or_else(|| p.branch.clone()),
                            repo: Some(p.repo.clone()),
                        }),
                )
                .collect()
        } else {
            vec![]
        };
        Self {
            stage,
            goal: mission.brief.goal.clone(),
            planned,
        }
    }
}

fn mission_key(session: &str) -> String {
    format!("session-mission:{session}")
}

pub fn mission(cx: &mut App, scope: Scope, session: &str) -> Entity<Resource<MissionView>> {
    let key = mission_key(session);
    let session = session.to_owned();
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: None,
        },
        vec![On::Mission],
        move |scope, cx| scope.session_mission(cx, session.clone()),
    )
}

pub fn mission_view<'a>(cx: &'a App, scope: &ScopeId, session: &str) -> Option<&'a MissionView> {
    resource::find_named::<MissionView>(cx, scope, &mission_key(session))?
        .read(cx)
        .value
        .as_ref()
}

fn overlap_targets(
    cx: &App,
    scope: &ScopeId,
    session: &str,
) -> (BTreeSet<String>, BTreeSet<String>) {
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
                checkouts.insert(m.path.clone());
            }
        }
    };
    if scope.is_local() {
        for (other_scope, other) in w.local_sessions() {
            add_peers(other_scope, other);
        }
    } else {
        for other in w.sessions_in(scope) {
            add_peers(scope, other);
        }
    }
    (repos, checkouts)
}

pub fn overlaps(cx: &mut App, session: &str) -> Entity<Resource<Vec<Overlap>>> {
    let scope = Workspace::get(cx).scope().clone();
    let (repos, checkouts) = overlap_targets(cx, scope.id(), session);
    let mut key = format!("session-overlaps\0{session}");
    for path in &checkouts {
        key.push('\0');
        key.push_str(path);
    }
    if let Some(existing) = resource::find_named(cx, scope.id(), &key) {
        return existing;
    }
    let on = checkouts
        .into_iter()
        .flat_map(|p| [On::Status, On::Head, On::Refs, On::Fetched].map(|on| on(p.clone())))
        .chain(
            repos
                .into_iter()
                .flat_map(|p| [On::Refs, On::Fetched, On::Head].map(|on| on(p.clone()))),
        )
        .collect();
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

pub fn commits_ahead(cx: &mut App, repo: &str, base: &str) -> Entity<Resource<Vec<CommitSummary>>> {
    let scope = Workspace::get(cx).scope().clone();
    let key = format!("session-commits\0{repo}\0{base}");
    let (repo, base) = (repo.to_owned(), base.to_owned());
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![On::Status(repo.clone())],
        move |scope, cx| scope.workset_commits(cx, repo.clone(), base.clone()),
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

pub fn compare_base(cx: &mut App, member: &Member) -> Entity<Resource<SessionBase>> {
    let scope = Workspace::get(cx).scope().clone();
    let key = base_key(member);
    let member = member.clone();
    resource::named_for_view(
        cx,
        scope,
        key,
        Policy {
            fresh_for: None,
            poll: None,
        },
        vec![
            On::Status(member.path.clone()),
            On::Status(member.repo.clone()),
        ],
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
    }
    crate::invalidate::rescan(cx);
}

/// Names the command that runs in a terminal of these folders.
struct ShellBlocker(fn(&[&str], &App) -> Option<String>);

impl Global for ShellBlocker {}

pub fn register_shell_blocker(cx: &mut App, find: fn(&[&str], &App) -> Option<String>) {
    cx.set_global(ShellBlocker(find));
}

pub fn blocker(
    scope: &ScopeId,
    set: &Workset,
    repos: Option<&[String]>,
    cx: &App,
) -> Option<String> {
    blocker_except(scope, set, repos, None, cx)
}

pub(crate) fn blocker_except(
    scope: &ScopeId,
    set: &Workset,
    repos: Option<&[String]>,
    except: Option<gpui::EntityId>,
    cx: &App,
) -> Option<String> {
    let paths: Vec<_> = set
        .members
        .iter()
        .filter(|m| repos.is_none_or(|repos| repos.contains(&m.repo)))
        .map(|m| m.path.as_str())
        .collect();
    for chat in crate::session::all(cx) {
        let exempt = except == Some(chat.entity_id());
        let chat = chat.read(cx);
        let owns = repos.is_none()
            && chat
                .who
                .workset
                .as_ref()
                .is_some_and(|(ws, id)| ws == &scope.workspace && id == &set.id);
        let doing = if !exempt && chat.busy() {
            "is working"
        } else if !chat.tasks.is_empty() {
            "has a background task running"
        } else {
            continue;
        };
        if owns || chat.repos(cx).iter().any(|p| paths.contains(&p.as_str())) {
            return Some(format!(
                "{} {doing} in {}.",
                chat.spec.provider.name,
                chat.items
                    .iter()
                    .find_map(crate::session::Item::asked)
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
    let looping = crate::session::plan_loop::plans(scope, cx)
        .find(|v| (repos.is_none() && v.workset == set.id) || paths.contains(&v.repo.as_str()));
    if let Some(plan) = looping {
        return Some(format!(
            "the plan loop in {} is at step {} of {}; stop it first.",
            plan.repo, plan.step.index, plan.total
        ));
    }
    if let Some(task) = crate::session::plan::at_work(cx, &set.id, repos.map(|_| &paths[..])) {
        return Some(format!(
            "a worker is on the task \"{task}\"; stop it first."
        ));
    }
    for path in &paths {
        for process in crate::proc::runs_in(cx, scope, path) {
            let p = process.read(cx);
            if p.running() {
                return Some(format!("{} is running.", p.name));
            }
        }
    }
    let command = cx
        .try_global::<ShellBlocker>()
        .and_then(|find| (find.0)(&paths, cx));
    if let Some(command) = command {
        return Some(format!("{command} is running in the terminal."));
    }
    if let Some(shell) = crate::pty::Ptys::get(cx).hosted_in(&paths) {
        return Some(format!("a shell is open in {shell}."));
    }
    Activity::global(cx)
        .read(cx)
        .ops
        .iter()
        .find(|op| {
            paths.contains(&op.repo.as_str())
                || set
                    .members
                    .iter()
                    .any(|m| m.repo == op.repo && repos.is_none_or(|repos| repos.contains(&m.repo)))
        })
        .map(|op| format!("{} is running.", op.label))
}

fn running(phase: &live::Phase) -> bool {
    matches!(
        phase,
        live::Phase::Preparing | live::Phase::Running | live::Phase::Ending
    )
}

pub fn running_work(cx: &App) -> Vec<String> {
    let name = |path: &str| {
        std::path::Path::new(path)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_owned()
    };
    let mut out: Vec<_> = crate::session::all(cx)
        .map(|s| s.read(cx))
        .filter(|s| s.is_worker() && s.workspace().is_local() && !s.quiet())
        .map(|s| format!("{} · {} worker", name(&s.spec.repo), s.spec.provider.name))
        .collect();
    for council in live::owners(cx) {
        let c = council.read(cx);
        if running(&c.phase) {
            out.push(format!("{} · Council: {}", name(&c.repo), c.title()));
        }
    }
    out.extend(crate::session::plan_loop::local_plans(cx).map(|p| {
        format!(
            "{} · plan loop, step {} of {}",
            name(&p.repo),
            p.step.index,
            p.total
        )
    }));
    out.extend(crate::session::plan::titles(cx).map(|title| format!("task · {title}")));
    out
}

#[cfg(test)]
mod tests;
