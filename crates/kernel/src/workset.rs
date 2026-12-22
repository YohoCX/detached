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
        !r.loading()
            && r.error.is_none()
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
                    .find_map(|item| match item {
                        crate::session::Item::User(text) => text.lines().next(),
                        _ => None,
                    })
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
    let shell = cx
        .try_global::<ShellBlocker>()
        .and_then(|find| (find.0)(&paths, cx))
        .or_else(|| crate::pty::Ptys::get(cx).hosted_in(&paths));
    if let Some(shell) = shell {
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
mod tests {
    use std::fs;
    use std::path::Path;
    use std::sync::Arc;

    use detached_core::git::runner::{Kind, out};
    use detached_core::git::testutil::Sandbox;
    use detached_core::git::worktree::RECIPE;
    use detached_core::sessions;
    use detached_core::store::{self, RepoStore, Scope};
    use gpui::TestAppContext;

    use super::*;
    use crate::resource::Interest;
    use crate::{blocking, invalidate, wait_until};

    #[gpui::test]
    fn a_held_overlap_check_reloads_on_peer_changes_and_never_polls(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let make = |branch: &str| {
            let path = sb.path(branch);
            let checkout = path.display().to_string();
            sb.git(&repo, &["worktree", "add", "-qb", branch, &checkout]);
            let set = sessions::adopt(&sb.state, &ws, branch, &[checkout]).unwrap();
            (set, path.join("shared.txt"))
        };
        let (active, file) = make("active");
        let (peer, peer_file) = make("peer");
        let main_repo = active.members[0].repo.clone();
        let active_checkout = active.members[0].path.clone();
        let peer_checkout = peer.members[0].path.clone();
        fs::write(file, "active edits").unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        cx.update(invalidate::watch);
        wait_until(cx, invalidate::watching);
        let interest = cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(&active.id, cx));
            let resource = overlaps(cx, &active.id);
            Interest::new(resource, cx)
        });
        let has = |cx: &App, count| {
            interest
                .loaded(cx)
                .filter(|r| !r.loading())
                .and_then(|r| r.value.as_ref())
                .is_some_and(|v| v.len() == count)
        };
        let settled = |cx: &App| {
            !invalidate::rescanning(cx)
                && invalidate::watching(cx)
                && !invalidate::status_loading(cx, &main_repo)
                && !invalidate::status_loading(cx, &active_checkout)
                && !invalidate::status_loading(cx, &peer_checkout)
                && has(cx, 0)
        };
        cx.run_until_parked();
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        let loads = cx.read(|cx| interest.read(cx).loads());
        cx.executor().advance_clock(Duration::from_secs(30));
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads,
            "no events, no reload"
        );
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads,
            "activation without changes does not reload"
        );
        cx.update(invalidate::deactivated);
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads + 2,
            "deactivated + activated reloads once per watched checkout"
        );

        cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(sessions::MAIN, cx));
        });
        cx.run_until_parked();
        wait_until(cx, settled);
        let loads = cx.read(|cx| interest.read(cx).loads());
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads,
            "activation on MAIN without deactivation does not reload"
        );
        cx.update(invalidate::deactivated);
        cx.update(invalidate::activated);
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads + 2,
            "deactivated + activated on MAIN reloads held session checkouts"
        );

        let loads = cx.read(|cx| interest.read(cx).loads());
        let scope = cx.read(|cx| Workspace::get(cx).local_id().clone());
        cx.update(|cx| invalidate::fetched(cx, &scope, &main_repo));
        wait_until(cx, settled);
        cx.run_until_parked();
        wait_until(cx, settled);
        assert_eq!(
            cx.read(|cx| interest.read(cx).loads()),
            loads + 1,
            "main repo fetch reloads overlaps once"
        );

        fs::write(&peer_file, "peer edits").unwrap();
        crate::wait_watched(cx, |cx| has(cx, 1));
        fs::remove_file(peer_file).unwrap();
        crate::wait_watched(cx, |cx| has(cx, 0));
    }

    #[gpui::test]
    fn a_held_session_base_counts_new_work_against_the_saved_commit(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let path = sb.path("linked").display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &path]);
        let set = sessions::adopt(&sb.state, &ws, "Topic", &[path]).unwrap();
        let release = sb.commit(&repo, "release", "release\n", "release");
        sb.git(
            &repo,
            &["update-ref", "refs/remotes/origin/release", &release],
        );
        let store = RepoStore::open(&sb.state, &repo).unwrap();
        let recipe = store
            .path(&sb.state, store::Kind::Recipes, Scope::Shared, RECIPE)
            .unwrap();
        std::fs::create_dir_all(recipe.parent().unwrap()).unwrap();
        std::fs::write(&recipe, "base = 'release'\n").unwrap();
        sb.git(&repo, &["add", ".detached"]);
        sb.git(&repo, &["commit", "-qm", "recipe"]);
        let Sandbox { dir: _dir, state } = sb;
        let env = state.env();
        let core = Arc::new(state);
        cx.update(|cx| crate::init(core.clone(), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let member = &set.members[0];
        let (base, _held) = cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx));
            assert_eq!(Workspace::get(cx).session_id(), set.id);
            let base = compare_base(cx, member);
            let held = Interest::new(base.clone(), cx);
            (base, held)
        });
        let check = |cx: &App, ahead| {
            let base = base.read(cx);
            !base.loading()
                && base.error.is_none()
                && base.value.as_ref().is_some_and(|v| {
                    v.reference == "origin/HEAD"
                        && v.comparison
                            .as_ref()
                            .is_ok_and(|c| (c.ahead, c.behind) == (ahead, 0))
                })
        };
        wait_until(cx, |cx| check(cx, 0));
        assert!(!cx.read(|cx| has_commits_ahead(cx, member)));

        let accept = cx.update(|cx| {
            blocking::run(cx, move || {
                let item = store.item(&core, store::Kind::Recipes, Scope::Shared, RECIPE)?;
                store.accept(&core, &item)
            })
        });
        cx.foreground_executor().block_test(accept).unwrap();
        out(
            &env,
            &repo,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/release",
            ],
            Kind::Write,
        )
        .unwrap();
        out(
            &env,
            Path::new(&member.path),
            &["commit", "-qm", "more work", "--allow-empty"],
            Kind::Write,
        )
        .unwrap();
        let status = cx.update(|cx| invalidate::status(cx, &member.path));
        cx.foreground_executor().block_test(status);
        wait_until(cx, |cx| check(cx, 1));
        assert!(cx.read(|cx| has_commits_ahead(cx, member)));
    }

    #[gpui::test]
    fn commits_ahead_lists_branch_commits_and_reloads_on_status(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let ws = sb.state.save_workspace("Office".into(), None).unwrap();
        sb.state
            .add_folder(Some(ws.clone()), repo.display().to_string())
            .unwrap();
        let path = sb.path("linked").display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "topic", &path]);
        sb.commit(Path::new(&path), "first.txt", "1\n", "first commit");
        let set = sessions::adopt(&sb.state, &ws, "Topic", std::slice::from_ref(&path)).unwrap();
        let Sandbox { dir: _dir, state } = sb;
        let env = state.env();
        let core = Arc::new(state);
        cx.update(|cx| crate::init(core, cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let (base, _held_base) = cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(&set.id, cx));
            let base = compare_base(cx, &set.members[0]);
            let held = Interest::new(base.clone(), cx);
            (base, held)
        });
        wait_until(cx, |cx| {
            base.read(cx)
                .value
                .as_ref()
                .is_some_and(|b| b.comparison.is_ok())
        });
        let merge_base = cx.read(|cx| {
            base.read(cx)
                .value
                .as_ref()
                .unwrap()
                .comparison
                .as_ref()
                .unwrap()
                .merge_base
                .clone()
        });
        let (commits, _held_commits) = cx.update(|cx| {
            let r = commits_ahead(cx, &path, &merge_base);
            let held = Interest::new(r.clone(), cx);
            (r, held)
        });
        wait_until(cx, |cx| {
            commits
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|list| list.len() == 1 && list[0].subject == "first commit")
        });
        out(
            &env,
            Path::new(&path),
            &["commit", "-qm", "second commit", "--allow-empty"],
            Kind::Write,
        )
        .unwrap();
        let status = cx.update(|cx| invalidate::status(cx, &path));
        cx.foreground_executor().block_test(status);
        wait_until(cx, |cx| {
            commits
                .read(cx)
                .value
                .as_ref()
                .is_some_and(|list| list.len() == 2 && list[0].subject == "second commit")
        });
    }

    #[test]
    fn mission_view_planned_matches_launched_workers_by_repo_and_omits_launched_loops() {
        use detached_core::sessions::mission::{Approval, Brief};
        use detached_core::sessions::plan_loop::{Plan, Step};

        let worker = |repo: Option<&str>, brief: &str| WorkAct {
            repo: repo.map(str::to_owned),
            brief: brief.into(),
            request_id: None,
            scope: None,
            agent: Default::default(),
            plugins: None,
        };
        let plan = Plan {
            repo: "/api".into(),
            branch: "topic".into(),
            steps: vec![Step {
                item: "Ship step".into(),
                check: "Check step".into(),
                paths: vec![],
            }],
            budget: Some(50),
            request_id: None,
            agent: Default::default(),
            plugins: None,
        };
        let mission = Mission {
            revision: 2,
            brief: Brief {
                goal: "Ship".into(),
                limits: "Scope".into(),
                acceptance: "Passes".into(),
                verification: "cargo test".into(),
                workers: vec![worker(Some("/api"), "Fix"), worker(Some("/web"), "Fix")],
                loops: vec![plan.clone()],
                ..Brief::default()
            },
            approval: Some(Approval {
                revision: 2,
                at: 1,
                decision: "ok".into(),
            }),
        };
        let launched = vec![Act::Work(worker(Some("/web"), "Fix")), Act::Loop(plan)];
        let view = MissionView::from_mission(&mission, &launched);
        assert_eq!(view.stage, MissionStage::Approved(2));
        assert_eq!(
            view.planned,
            vec![Assignment {
                kind: AssignmentKind::Worker,
                title: "Fix".into(),
                repo: Some("/api".into()),
            }]
        );
    }

    #[test]
    fn mission_view_matches_workers_and_loops_by_plugins() {
        use detached_core::sessions::mission::{Approval, Brief};
        use detached_core::sessions::plan_loop::{Plan, Step};

        let worker = |repo: Option<&str>, plugins: Option<Vec<&str>>| WorkAct {
            repo: repo.map(str::to_owned),
            brief: "Fix".into(),
            request_id: None,
            scope: None,
            agent: Default::default(),
            plugins: plugins.map(|v| v.into_iter().map(str::to_owned).collect()),
        };
        let plan = |plugins: Option<Vec<&str>>| Plan {
            repo: "/api".into(),
            branch: "topic".into(),
            steps: vec![Step {
                item: "Ship step".into(),
                check: "Check step".into(),
                paths: vec![],
            }],
            budget: Some(50),
            request_id: None,
            agent: Default::default(),
            plugins: plugins.map(|v| v.into_iter().map(str::to_owned).collect()),
        };
        let mission = Mission {
            revision: 2,
            brief: Brief {
                goal: "Ship".into(),
                limits: "Scope".into(),
                acceptance: "Passes".into(),
                verification: "cargo test".into(),
                workers: vec![
                    worker(None, Some(vec!["a"])),
                    worker(Some("/api"), Some(vec!["b"])),
                ],
                loops: vec![plan(Some(vec!["a"])), plan(Some(vec!["b"]))],
                ..Brief::default()
            },
            approval: Some(Approval {
                revision: 2,
                at: 1,
                decision: "ok".into(),
            }),
        };
        let launched = vec![
            Act::Work(worker(Some("/api"), Some(vec!["a"]))),
            Act::Loop(plan(Some(vec!["b"]))),
            Act::Loop(plan(Some(vec!["b"]))),
        ];
        let view = MissionView::from_mission(&mission, &launched);
        assert_eq!(
            view.planned,
            vec![
                Assignment {
                    kind: AssignmentKind::Worker,
                    title: "Fix".into(),
                    repo: Some("/api".into()),
                },
                Assignment {
                    kind: AssignmentKind::Loop { steps: 1 },
                    title: "Ship step".into(),
                    repo: Some("/api".into()),
                },
            ]
        );
    }
}
