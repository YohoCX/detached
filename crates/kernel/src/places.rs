//! Places: sessions of any local or remote workspace, loaded lazily through `Call::Sessions`.

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use detached_core::error::{Error, Result};
use detached_core::sessions::tasks::{List, State as TaskState};
use detached_core::sessions::{self, MAIN, MAIN_NAME, Workset};
use detached_core::state::AppState;
use gpui::{App, Entity, Task};
use serde::{Deserialize, Serialize};

use crate::calls::{Machine, Scope, ScopeId};
use crate::chat::{self, State as ChatState};
use crate::council::owner::{council_mission, fix_mission};
use crate::council::{fixes, live};
use crate::inbox;
use crate::remote::{LinkState, Remote};
use crate::resource::{self, Policy, Resource};
use crate::waiting;
use crate::workset::tasks;
use crate::workspace::Workspace;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPlace {
    pub id: String,
    pub name: String,
    pub mission: bool,
    pub asks: usize,
    pub working: usize,
}

pub(crate) struct Counts {
    asks: HashMap<String, usize>,
    working: HashMap<String, usize>,
}

impl Counts {
    pub(crate) fn capture(scope: &ScopeId, cx: &App) -> Self {
        let mut asks = waiting::session_wait_counts(scope, cx);
        let mut working = HashMap::new();
        for run in live::all_in(scope, cx) {
            let c = run.read(cx);
            let (id, _) = council_mission(scope, c, cx);
            if c.paused_for_owner() && c.phase == live::Phase::Running && c.state.ended.is_none() {
                *asks.entry(id).or_default() += 1;
            } else if matches!(
                c.phase,
                live::Phase::Preparing | live::Phase::Running | live::Phase::Ending
            ) && c.state.ended.is_none()
            {
                *working.entry(id).or_default() += 1;
            }
        }
        for fix in fixes::all_in(scope, cx) {
            let f = fix.read(cx);
            if f.phase.active() {
                let (id, _) = fix_mission(scope, f, cx);
                *working.entry(id).or_default() += 1;
            }
        }
        let mut chats = HashSet::new();
        for c in chat::all(scope, cx) {
            let chat = c.read(cx);
            let id = chat.owner().map_or(MAIN, |(_, id)| id);
            chats.extend(chat.current().map(|s| s.read(cx).entry_id().to_owned()));
            match chat.state(cx) {
                ChatState::Failed => *asks.entry(id.to_owned()).or_default() += 1,
                ChatState::Waiting => {}
                at if at == ChatState::Working
                    || chat.current().is_some_and(|s| !s.read(cx).quiet()) =>
                {
                    *working.entry(id.to_owned()).or_default() += 1;
                }
                _ => {}
            }
        }
        for s in inbox::workers(scope, cx) {
            let s = s.read(cx);
            if s.workspace() == scope && s.busy() && !chats.contains(s.entry_id()) {
                let id = s.who.workset.as_ref().map_or(MAIN, |(_, id)| id);
                *working.entry(id.to_owned()).or_default() += 1;
            }
        }
        for set in Workspace::get(cx)
            .sessions_in(scope)
            .iter()
            .filter(|s| s.visible())
        {
            if set
                .members
                .iter()
                .any(|m| m.state.usable() && pipeline_running(scope, &m.path, cx))
            {
                *working.entry(set.id.clone()).or_default() += 1;
            }
        }
        Self { asks, working }
    }

    fn with_tasks<'a>(mut self, all: impl IntoIterator<Item = (&'a String, &'a List)>) -> Self {
        for (id, list) in all {
            for task in &list.tasks {
                let counts = match task.state {
                    TaskState::Waiting => &mut self.asks,
                    TaskState::Now => &mut self.working,
                    _ => continue,
                };
                *counts.entry(id.clone()).or_default() += 1;
            }
        }
        self
    }

    fn build(mut self, sets: impl IntoIterator<Item = Workset>) -> Vec<SessionPlace> {
        let mut out: Vec<SessionPlace> = sets
            .into_iter()
            .filter(Workset::visible)
            .map(|set| SessionPlace {
                asks: self.asks.remove(&set.id).unwrap_or(0),
                working: self.working.remove(&set.id).unwrap_or(0),
                id: set.id,
                name: set.name,
                mission: true,
            })
            .collect();
        out.push(SessionPlace {
            id: MAIN.into(),
            name: MAIN_NAME.into(),
            mission: false,
            asks: self.asks.remove(MAIN).unwrap_or(0),
            working: self.working.remove(MAIN).unwrap_or(0),
        });
        out
    }
}

pub(crate) fn list(core: &AppState, workspace: &str, counts: Counts) -> Result<Vec<SessionPlace>> {
    if workspace.is_empty() {
        return Ok(vec![]);
    }
    let listing = sessions::list(core, workspace)?;
    let tasks = sessions::tasks::all(core, workspace)?;
    Ok(counts.with_tasks(&tasks).build(listing.sets))
}

fn sessions_key(machine: &Machine, workspace: &str) -> String {
    match machine {
        Machine::Local => format!("places.sessions:local:{workspace}"),
        Machine::Host(host) => format!("places.sessions:host:{host}:{workspace}"),
    }
}

fn load_sessions(
    machine: &Machine,
    workspace: String,
    cx: &App,
) -> Task<Result<Vec<SessionPlace>>> {
    if matches!(machine, Machine::Local) {
        return Scope::local(workspace.clone()).sessions(cx, workspace);
    }
    let route = Remote::all(cx)
        .into_iter()
        .filter(|r| &r.read(cx).scope().id().machine == machine)
        .max_by_key(|r| {
            let r = r.read(cx);
            (
                r.state() == &LinkState::Online,
                r.scope().id().workspace == workspace,
            )
        });
    match route {
        Some(remote) => remote.read(cx).scope().sessions(cx, workspace),
        None => Task::ready(Err(Error::Other("Host is offline".into()))),
    }
}

/// Sessions in `(machine, workspace)`, loaded via `Call::Sessions` through the host's existing link.
pub fn sessions(
    cx: &mut App,
    machine: Machine,
    workspace: String,
) -> Entity<Resource<Vec<SessionPlace>>> {
    let key = sessions_key(&machine, &workspace);
    resource::get(cx, key, move || {
        Resource::from_task(
            Policy {
                fresh_for: Some(Duration::ZERO),
                poll: None,
            },
            move |cx| load_sessions(&machine, workspace.clone(), cx),
        )
    })
}

/// Already-loaded sessions for `scope`: live for a workspace on screen, else as last loaded.
pub fn loaded_sessions(cx: &App, scope: &ScopeId) -> Option<Vec<SessionPlace>> {
    let ws = Workspace::get(cx);
    let live = || {
        let counts = ws.loaded_in(scope).then(|| Counts::capture(scope, cx))?;
        let tasks = tasks::loaded_all(cx, scope).into_iter().flatten();
        let sets = ws.sessions_in(scope).iter().cloned();
        Some(counts.with_tasks(tasks).build(sets))
    };
    if Workspace::all(cx).any(|w| w.scope_id() == scope)
        && let Some(all) = live()
    {
        return Some(all);
    }
    let key = sessions_key(&scope.machine, &scope.workspace);
    resource::find::<Vec<SessionPlace>>(cx, &key)
        .and_then(|r| r.read(cx).value.clone())
        .or_else(live)
}

/// How many missions of `scope` work, and how many wait for the person.
pub fn activity(cx: &App, scope: &ScopeId) -> (usize, usize) {
    let all = loaded_sessions(cx, scope).unwrap_or_default();
    let waits = all.iter().filter(|m| m.asks > 0).count();
    let working = all.iter().filter(|m| m.asks == 0 && m.working > 0);
    (working.count(), waits)
}

fn pipeline_running(scope: &ScopeId, path: &str, cx: &App) -> bool {
    let Some(status) =
        crate::repo::Repo::get_in(cx, scope, path).and_then(crate::repo::Repo::status)
    else {
        return false;
    };
    if status.upstream.is_some() && !status.upstream_gone && status.ahead > 0 {
        return false;
    }
    let Some(head) = status.head.as_deref() else {
        return false;
    };
    let mrs = crate::forge::loaded_mrs(cx, scope, path);
    let Some(mr) = mrs
        .iter()
        .find(|mr| mr.state == detached_core::types::MrState::Open && mr.head_sha == head)
    else {
        return false;
    };
    if let Some(res) = crate::forge::loaded_pipelines_in(cx, scope, path, Some(mr.number))
        && let Some(runs) = res.read(cx).value.as_deref()
    {
        return crate::forge::worst(&crate::forge::last_runs(runs))
            .is_some_and(|p| crate::forge::active(&p.status));
    }
    mr.pipeline.as_ref().is_some_and(crate::forge::active)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use detached_core::api;
    use detached_core::git::testutil::Sandbox;
    use detached_core::sessions;

    use super::*;
    use crate::resource::Interest;

    #[gpui::test]
    fn call_sessions_lists_local_and_unsubscribed_host_workspace_over_loopback(
        cx: &mut gpui::TestAppContext,
    ) {
        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo_a = sb.clone_pair("api");
        let (ws1, _) = api::add_folder_in(&sb.state, None, repo_a.display().to_string()).unwrap();
        let ws2 = api::save_workspace(&sb.state, "Second".into(), None).unwrap();
        let repo_b = sb.clone_pair("web");
        api::add_folder_in(&sb.state, Some(ws2.clone()), repo_b.display().to_string()).unwrap();
        let tree = sb.path("topic");
        sb.git(
            &repo_b,
            &["worktree", "add", "-b", "topic", tree.to_str().unwrap()],
        );
        let saved =
            sessions::adopt(&sb.state, &ws2, "Payments", &[tree.display().to_string()]).unwrap();

        host.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });

        // Subscribe only to ws1, then query sessions of ws2 through ws1's Remote.
        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("studio".into(), ws1.clone(), server, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

        let res = cx.update(|cx| sessions(cx, Machine::Host("studio".into()), ws2.clone()));
        let held = cx.update(|cx| Interest::new(res.clone(), cx));
        crate::wait_until(cx, |cx| {
            held.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });
        let list = cx.read(|cx| res.read(cx).value.clone().unwrap());
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].id, saved.id);
        assert_eq!(list[0].name, "Payments");
        assert!(list[0].mission);
        assert_eq!(list[1].id, MAIN);
        assert!(!list[1].mission);

        // Local path uses blocking::run and also returns MAIN.
        let local_ws = host.read(|cx| Workspace::get(cx).local_id().workspace.clone());
        let local_res = host.update(|cx| sessions(cx, Machine::Local, local_ws));
        let local_held = host.update(|cx| Interest::new(local_res.clone(), cx));
        crate::wait_until(&mut host, |cx| {
            local_held
                .loaded(cx)
                .and_then(|r| r.value.as_ref())
                .is_some()
        });
        let local_list = host.read(|cx| local_res.read(cx).value.clone().unwrap());
        assert!(local_list.iter().any(|s| s.id == MAIN));
    }

    #[gpui::test]
    fn places_count_waiting_tasks_and_non_ask_waits_by_mission(cx: &mut gpui::TestAppContext) {
        let _client = crate::boot(cx);
        let mut host = cx.new_app();
        let sb = Sandbox::new();
        let repo_a = sb.clone_pair("api");
        let (ws1, _) = api::add_folder_in(&sb.state, None, repo_a.display().to_string()).unwrap();
        let ws2 = api::save_workspace(&sb.state, "Other".into(), None).unwrap();
        let repo_b = sb.clone_pair("web");
        api::add_folder_in(&sb.state, Some(ws2.clone()), repo_b.display().to_string()).unwrap();
        let tree_w = sb.path("waiting-tree");
        let tree_n = sb.path("working-tree");
        sb.git(
            &repo_b,
            &["worktree", "add", "-b", "wait", tree_w.to_str().unwrap()],
        );
        sb.git(
            &repo_b,
            &["worktree", "add", "-b", "work", tree_n.to_str().unwrap()],
        );
        let waiting =
            sessions::adopt(&sb.state, &ws2, "Wait", &[tree_w.display().to_string()]).unwrap();
        let working =
            sessions::adopt(&sb.state, &ws2, "Work", &[tree_n.display().to_string()]).unwrap();

        let core = Arc::new(sb.state);
        host.update(|cx| crate::init(core.clone(), cx));
        crate::wait_until(&mut host, |cx| {
            crate::settings::loaded(cx) && !crate::invalidate::rescanning(cx)
        });
        sessions::tasks::edit(
            &core,
            &ws2,
            &waiting.id,
            &sessions::tasks::Edit::add("Need answer".into(), TaskState::Waiting),
        )
        .unwrap();
        sessions::tasks::edit(
            &core,
            &ws2,
            &waiting.id,
            &sessions::tasks::Edit::add("Second wait".into(), TaskState::Waiting),
        )
        .unwrap();
        sessions::tasks::edit(
            &core,
            &ws2,
            &working.id,
            &sessions::tasks::Edit::add("Runs".into(), TaskState::Next),
        )
        .unwrap();
        sessions::tasks::change_task(&core, (&ws2, &working.id), 1, |t| {
            t.state = TaskState::Now;
        })
        .unwrap();

        let remote = host.read(|server| {
            cx.update(|cx| Remote::loopback("studio".into(), ws1.clone(), server, cx))
        });
        crate::wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);

        let scope = ScopeId {
            machine: Machine::Host("studio".into()),
            workspace: ws2.clone(),
        };
        let res = cx.update(|cx| sessions(cx, Machine::Host("studio".into()), ws2));
        let held = cx.update(|cx| Interest::new(res.clone(), cx));
        crate::wait_until(cx, |cx| {
            held.loaded(cx).and_then(|r| r.value.as_ref()).is_some()
        });
        let list = cx.read(|cx| res.read(cx).value.clone().unwrap());
        let w_row = list.iter().find(|s| s.id == waiting.id).unwrap();
        assert_eq!(w_row.asks, 2);
        let n_row = list.iter().find(|s| s.id == working.id).unwrap();
        assert_eq!(n_row.working, 1);
        assert_eq!(cx.read(|cx| activity(cx, &scope)), (1, 1));

        for id in [1, 2] {
            let done = |t: &mut sessions::tasks::Task| t.state = TaskState::Done;
            sessions::tasks::change_task(&core, (&scope.workspace, &waiting.id), id, done).unwrap();
        }
        cx.update(|cx| held.refresh(cx));
        crate::wait_until(cx, |cx| activity(cx, &scope) == (1, 0));
    }

    #[gpui::test]
    fn running_pipeline_counts_as_working_in_places(cx: &mut gpui::TestAppContext) {
        use detached_core::types::{
            MergeRequest, MrFilter, MrState, Pipeline, PipelineStatus, Project, Provider,
        };

        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let (ws, _) = api::add_folder_in(&sb.state, None, repo.display().to_string()).unwrap();
        let tree = sb.path("retry");
        let checkout = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "retry", &checkout]);
        sb.commit(&tree, "work.txt", "done\n", "Work");
        sessions::adopt(&sb.state, &ws, "Retry", std::slice::from_ref(&checkout)).unwrap();

        cx.update(|cx| crate::init(Arc::new(sb.state), cx));
        crate::wait_until(cx, |cx| {
            crate::settings::loaded(cx)
                && !crate::invalidate::rescanning(cx)
                && crate::repo::Repo::get(cx, &checkout)
                    .and_then(crate::repo::Repo::status)
                    .and_then(|s| s.head.as_ref())
                    .is_some()
        });
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let scope_id = scope.id().clone();
        let head = cx.read(|cx| {
            crate::repo::Repo::get(cx, &checkout)
                .unwrap()
                .status()
                .unwrap()
                .head
                .clone()
                .unwrap()
        });
        assert_eq!(cx.read(|cx| activity(cx, &scope_id)), (0, 0));

        let project = Project {
            host: "forge.test".into(),
            path: "group/api".into(),
        };
        let mut mr = MergeRequest {
            provider: Provider::Gitlab,
            number: 42,
            title: "Retry".into(),
            description: String::new(),
            state: MrState::Open,
            draft: false,
            author: "tester".into(),
            source_project: project.clone(),
            source_branch: "retry".into(),
            target_project: project.clone(),
            target_branch: "main".into(),
            base_sha: "base".into(),
            start_sha: String::new(),
            head_sha: head.clone(),
            labels: vec![],
            reviewers: vec![],
            approved_by: vec![],
            approved: false,
            approvals_required: None,
            has_conflicts: false,
            blocking: None,
            merge_methods: vec![],
            squash: false,
            delete_source_branch: false,
            can_delete_source_branch: false,
            auto_merge: false,
            pipeline: None,
            web_url: String::new(),
            project_url: String::new(),
            updated: 1,
        };
        let pipe = |status| Pipeline {
            id: 1,
            workflow_id: None,
            project: project.clone(),
            status,
            ref_: "retry".into(),
            sha: head.clone(),
            source: "merge_request_event".into(),
            created: 1,
            started: None,
            finished: None,
            web_url: String::new(),
            cancellable: false,
            retryable: false,
        };

        let (mr_res, pipe_res) = cx.update(|cx| {
            let mr_res = crate::forge::mrs(cx, scope.clone(), &checkout, MrFilter::Open);
            mr_res.update(cx, |r, _| {
                r.value = Some(crate::forge::Listed::Mrs(vec![mr.clone()]));
            });
            let pipe_res =
                crate::forge::pipelines(cx, scope.clone(), &checkout, Some(42), false, None);
            pipe_res.update(cx, |r, _| {
                r.value = Some(vec![pipe(PipelineStatus::Running)])
            });
            (mr_res, pipe_res)
        });
        assert_eq!(cx.read(|cx| activity(cx, &scope_id)), (1, 0));

        cx.update(|cx| {
            pipe_res.update(cx, |r, _| {
                r.value = Some(vec![pipe(PipelineStatus::Success)])
            });
        });
        assert_eq!(cx.read(|cx| activity(cx, &scope_id)), (0, 0));

        cx.update(|cx| {
            pipe_res.update(cx, |r, _| r.value = None);
            mr.pipeline = Some(PipelineStatus::Running);
            mr_res.update(cx, |r, _| {
                r.value = Some(crate::forge::Listed::Mrs(vec![mr]));
            });
        });
        assert_eq!(cx.read(|cx| activity(cx, &scope_id)), (1, 0));
    }
}
