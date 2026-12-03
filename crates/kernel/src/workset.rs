use std::time::Duration;

use detached_core::api::SessionBase;
use detached_core::sessions::{Member, Overlap, Workset};
use detached_core::types::CommitSummary;
use gpui::{App, Entity, Global};
use serde::{Deserialize, Serialize};

use crate::activity::Activity;
use crate::calls::ScopeId;
use crate::council::live;
use crate::resource::{self, On, Policy, Resource};
use crate::workspace::Workspace;

pub mod acceptance;
pub mod assembly;
pub mod tasks;

const OVERLAP_POLL: Duration = Duration::from_secs(5);

pub fn overlaps(cx: &mut App, session: &str) -> Entity<Resource<Vec<Overlap>>> {
    let scope = Workspace::get(cx).scope().clone();
    let session = session.to_owned();
    resource::named(
        cx,
        scope,
        format!("session-overlaps:{session}"),
        Policy {
            fresh_for: Some(Duration::ZERO),
            poll: Some((OVERLAP_POLL, |_| true)),
        },
        vec![],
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
    resource::named(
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
    resource::named(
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
    let paths: Vec<_> = set
        .members
        .iter()
        .filter(|m| repos.is_none_or(|repos| repos.contains(&m.repo)))
        .map(|m| m.path.as_str())
        .collect();
    for chat in crate::session::all(cx) {
        let chat = chat.read(cx);
        let owns = repos.is_none()
            && chat
                .who
                .workset
                .as_ref()
                .is_some_and(|(ws, id)| ws == &scope.workspace && id == &set.id);
        let doing = if chat.busy() {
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
    fn a_held_overlap_check_polls_the_other_sessions_worktree(cx: &mut TestAppContext) {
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
        let (_, peer_file) = make("peer");
        fs::write(file, "active edits").unwrap();
        let Sandbox { dir: _dir, state } = sb;
        cx.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let interest = cx.update(|cx| {
            Workspace::global(cx).update(cx, |w, cx| w.switch_session(&active.id, cx));
            let resource = overlaps(cx, &active.id);
            Interest::new(resource, cx)
        });
        let has = |cx: &App, count| {
            interest
                .loaded(cx)
                .and_then(|r| r.value.as_ref())
                .is_some_and(|v| v.len() == count)
        };
        wait_until(cx, |cx| has(cx, 0));
        fs::write(&peer_file, "peer edits").unwrap();
        cx.executor().advance_clock(OVERLAP_POLL);
        wait_until(cx, |cx| has(cx, 1));
        fs::remove_file(peer_file).unwrap();
        cx.executor().advance_clock(OVERLAP_POLL);
        wait_until(cx, |cx| has(cx, 0));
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
}
