use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use detached_core::api::{self, SessionBase};
use detached_core::backend::{Kind, Spec};
use detached_core::error::{Error, Result};
use detached_core::git::worktree::{Cleanup, Preview, check_branch};
use detached_core::host::AssembleAct;
use detached_core::sessions::finish;
use detached_core::sessions::tasks::{self, Edit as TaskEdit};
use detached_core::sessions::{
    self, Assembly, Candidate, Job, Member, Overlap, Plan, Request, Workset,
};
use detached_core::state::{AppState, Cancel};
use detached_core::types::{CommitSummary, RepoInfo};
use gpui::{App, AsyncApp, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::activity::Activity;
use crate::workset::{self, Change};
use crate::workspace::Workspace;
use crate::{chat, session};

type Inspection<T> = std::result::Result<T, String>;
pub type InspectWorktrees = Vec<(Member, Inspection<Cleanup>)>;

#[derive(Serialize, Deserialize)]
pub struct ProvisionPreview {
    pub shared: Inspection<()>,
    pub rows: Vec<Inspection<Preview>>,
}

#[derive(Serialize, Deserialize)]
pub enum WorksetQuery {
    Candidates,
    Preview {
        shared: Option<(String, String)>,
        requests: Vec<Request>,
    },
    Inspect(String),
    DeletePreview(Vec<String>),
    Overlaps {
        session: String,
        repos: Vec<String>,
    },
    Compare(Box<Member>),
    Commits {
        repo: String,
        base: String,
    },
    AssemblyRepositories,
    PreviewAssembly {
        id: String,
        act: AssembleAct,
    },
    Tasks,
    FinishDraft(String),
    Mission(String),
}

#[derive(Serialize, Deserialize)]
pub enum EditSession {
    Adopt {
        name: String,
        paths: Vec<String>,
    },
    Rename {
        id: String,
        name: String,
    },
    AddExisting {
        id: String,
        path: String,
    },
    Archive(String),
    Delete(Vec<String>),
    Resume(String),
    Drop {
        id: String,
        repo: String,
    },
    Assemble {
        id: String,
        act: AssembleAct,
        approved: Assembly,
    },
    Tasks {
        id: String,
        edit: TaskEdit,
    },
}

#[derive(Serialize, Deserialize)]
pub enum RunWorkset {
    Create {
        name: String,
        branch: String,
        requests: Vec<Request>,
    },
    Add {
        id: String,
        request: Request,
    },
    Resume(String),
    Change {
        id: String,
        repos: Vec<String>,
        action: Change,
    },
}

#[derive(Serialize, Deserialize)]
pub struct WorksetRun {
    pub set: Workset,
    pub discarded: bool,
    pub stopped: bool,
    pub error: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum WorksetReply {
    Candidates(Vec<Candidate>),
    Preview(ProvisionPreview),
    Inspected(InspectWorktrees),
    Deletions(Vec<Plan>),
    Overlaps(Vec<Overlap>),
    Compared(SessionBase),
    Commits(Vec<CommitSummary>),
    AssemblyRepositories(Vec<RepoInfo>),
    AssemblyPreview(Assembly),
    Saved(Option<Workset>),
    Ran(WorksetRun),
    Tasks(workset::tasks::Tasks),
    FinishDraft(finish::Summary),
    Mission(workset::MissionView),
}

impl Scope {
    fn workset_query<T: 'static>(
        &self,
        cx: &App,
        query: WorksetQuery,
        take: impl FnOnce(WorksetReply) -> Option<T> + 'static,
    ) -> Task<Result<T>> {
        self.query(cx, Call::WorksetQuery(query), |reply| match reply {
            Reply::Workset(reply) => take(reply).ok_or_else(invalid),
            _ => Err(invalid()),
        })
    }

    pub fn worktree_candidates(&self, cx: &App) -> Task<Result<Vec<Candidate>>> {
        self.workset_query(cx, WorksetQuery::Candidates, |reply| match reply {
            WorksetReply::Candidates(rows) => Some(rows),
            _ => None,
        })
    }

    pub fn preview_provision(
        &self,
        cx: &App,
        shared: Option<(String, String)>,
        requests: Vec<Request>,
    ) -> Task<Result<ProvisionPreview>> {
        self.workset_query(
            cx,
            WorksetQuery::Preview { shared, requests },
            |reply| match reply {
                WorksetReply::Preview(preview) => Some(preview),
                _ => None,
            },
        )
    }

    pub fn inspect_worktrees(&self, cx: &App, id: String) -> Task<Result<InspectWorktrees>> {
        self.workset_query(cx, WorksetQuery::Inspect(id), |reply| match reply {
            WorksetReply::Inspected(rows) => Some(rows),
            _ => None,
        })
    }

    pub fn preview_delete(&self, cx: &App, ids: Vec<String>) -> Task<Result<Vec<Plan>>> {
        let remote = !self.id.is_local();
        let task = self.workset_query(cx, WorksetQuery::DeletePreview(ids), |reply| match reply {
            WorksetReply::Deletions(plans) => Some(plans),
            _ => None,
        });
        cx.spawn(async move |_| task.await.map_err(|e| older_host(e, remote)))
    }

    pub(crate) fn workset_overlaps(
        &self,
        cx: &App,
        session: String,
        repos: Vec<String>,
    ) -> Task<Result<Vec<Overlap>>> {
        self.workset_query(
            cx,
            WorksetQuery::Overlaps { session, repos },
            |reply| match reply {
                WorksetReply::Overlaps(rows) => Some(rows),
                _ => None,
            },
        )
    }

    pub(crate) fn compare_workset_base(
        &self,
        cx: &App,
        member: Member,
    ) -> Task<Result<SessionBase>> {
        self.workset_query(
            cx,
            WorksetQuery::Compare(Box::new(member)),
            |reply| match reply {
                WorksetReply::Compared(base) => Some(base),
                _ => None,
            },
        )
    }

    pub(crate) fn workset_commits(
        &self,
        cx: &App,
        repo: String,
        base: String,
    ) -> Task<Result<Vec<CommitSummary>>> {
        self.workset_query(
            cx,
            WorksetQuery::Commits { repo, base },
            |reply| match reply {
                WorksetReply::Commits(commits) => Some(commits),
                _ => None,
            },
        )
    }

    pub fn assembly_repositories(&self, cx: &App) -> Task<Result<Vec<RepoInfo>>> {
        self.workset_query(
            cx,
            WorksetQuery::AssemblyRepositories,
            |reply| match reply {
                WorksetReply::AssemblyRepositories(rows) => Some(rows),
                _ => None,
            },
        )
    }

    pub fn preview_assembly(
        &self,
        cx: &App,
        id: String,
        act: AssembleAct,
    ) -> Task<Result<Assembly>> {
        self.workset_query(
            cx,
            WorksetQuery::PreviewAssembly { id, act },
            |reply| match reply {
                WorksetReply::AssemblyPreview(plan) => Some(plan),
                _ => None,
            },
        )
    }

    pub(crate) fn session_tasks(&self, cx: &App) -> Task<Result<workset::tasks::Tasks>> {
        self.workset_query(cx, WorksetQuery::Tasks, |reply| match reply {
            WorksetReply::Tasks(tasks) => Some(tasks),
            _ => None,
        })
    }

    pub(crate) fn session_mission(
        &self,
        cx: &App,
        session: String,
    ) -> Task<Result<workset::MissionView>> {
        self.workset_query(cx, WorksetQuery::Mission(session), |reply| match reply {
            WorksetReply::Mission(mission) => Some(mission),
            _ => None,
        })
    }

    pub fn finish_draft(&self, cx: &App, session: String) -> Task<Result<finish::Summary>> {
        self.workset_query(
            cx,
            WorksetQuery::FinishDraft(session),
            |reply| match reply {
                WorksetReply::FinishDraft(summary) => Some(summary),
                _ => None,
            },
        )
    }

    pub(crate) fn edit_tasks(&self, cx: &App, id: String, edit: TaskEdit) -> Task<Result<()>> {
        self.edit(
            cx,
            Call::EditSession(EditSession::Tasks { id, edit }),
            |reply| match reply {
                Reply::Workset(WorksetReply::Saved(None)) => Ok(()),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_session(&self, cx: &App, edit: EditSession) -> Task<Result<Option<Workset>>> {
        self.edit(cx, Call::EditSession(edit), |reply| match reply {
            Reply::Workset(WorksetReply::Saved(set)) => Ok(set),
            _ => Err(invalid()),
        })
    }

    pub fn run_workset(&self, cx: &App, tag: String, run: RunWorkset) -> Task<Result<WorksetRun>> {
        self.edit(cx, Call::RunWorkset { tag, run }, |reply| match reply {
            Reply::Workset(WorksetReply::Ran(outcome)) => Ok(outcome),
            _ => Err(invalid()),
        })
    }
}

pub(super) fn query(core: &AppState, ws: &str, query: WorksetQuery) -> Result<Reply> {
    let reply = match query {
        WorksetQuery::Candidates => WorksetReply::Candidates(sessions::candidates(core, ws)?),
        WorksetQuery::Preview { shared, requests } => WorksetReply::Preview(ProvisionPreview {
            shared: shared.map_or(Ok(()), |(repo, branch)| {
                check_branch(core, Path::new(&repo), &branch).map_err(|e| e.to_string())
            }),
            rows: requests
                .iter()
                .map(|request| sessions::preview(core, ws, request).map_err(|e| e.to_string()))
                .collect(),
        }),
        WorksetQuery::Inspect(id) => WorksetReply::Inspected(
            sessions::cleanup_preview(core, ws, &id)?
                .into_iter()
                .map(|(m, p)| (m, p.map_err(|e| e.to_string())))
                .collect(),
        ),
        WorksetQuery::DeletePreview(ids) => {
            WorksetReply::Deletions(sessions::delete_preview(core, ws, &ids)?)
        }
        WorksetQuery::Overlaps { session, repos } => {
            WorksetReply::Overlaps(sessions::overlaps(core, &session, &repos)?)
        }
        WorksetQuery::Compare(member) => {
            WorksetReply::Compared(api::compare_session_base(core, &member)?)
        }
        WorksetQuery::Commits { repo, base } => {
            WorksetReply::Commits(api::range_log(core, &repo, &base, "HEAD")?)
        }
        WorksetQuery::AssemblyRepositories => {
            WorksetReply::AssemblyRepositories(sessions::assembly_repositories(core, ws)?)
        }
        WorksetQuery::PreviewAssembly { id, act } => {
            WorksetReply::AssemblyPreview(sessions::preview_assembly(core, ws, &id, &act)?)
        }
        WorksetQuery::Tasks => WorksetReply::Tasks(tasks::all(core, ws)?),
        WorksetQuery::FinishDraft(id) => WorksetReply::FinishDraft(finish::draft(core, ws, &id)?),
        WorksetQuery::Mission(id) => WorksetReply::Mission(if id == sessions::MAIN {
            workset::MissionView::default()
        } else {
            let owner = (ws.to_owned(), id);
            let mission = sessions::mission::get(core, &owner)?;
            let launched = if mission.approved() {
                sessions::mission::launched(core, &owner, mission.revision)?
            } else {
                vec![]
            };
            workset::MissionView::from_mission(&mission, &launched)
        }),
    };
    Ok(Reply::Workset(reply))
}

pub(super) fn edit(edit: EditSession, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let guard = match &edit {
        EditSession::Archive(id) => check_idle(scope, id, None, cx),
        EditSession::Delete(ids) => ids
            .iter()
            .try_for_each(|id| check_idle(scope, id, None, cx)),
        EditSession::Drop { id, repo } => {
            check_idle(scope, id, Some(std::slice::from_ref(repo)), cx)
        }
        _ => Ok(()),
    };
    if let Err(e) = guard {
        return Task::ready(Err(e));
    }
    if let EditSession::Tasks { id, edit } = edit {
        let done = workset::tasks::apply(cx, scope.workspace.clone(), id, move |core, ws, id| {
            tasks::edit(core, ws, id, &edit)
        });
        return cx.spawn(async move |_| {
            done.await
                .map(|_| Reply::Workset(WorksetReply::Saved(None)))
        });
    }
    if let EditSession::Delete(ids) = edit {
        return delete_sessions(scope.clone(), ids, cx);
    }
    if let EditSession::Assemble { id, act, approved } = edit {
        let (_, done) = workset::assembly::apply(scope.clone(), id, act, approved, cx);
        return cx.spawn(async move |_| {
            done.await
                .map(|set| Reply::Workset(WorksetReply::Saved(Some(set))))
        });
    }
    let archived = match &edit {
        EditSession::Archive(id) => Some(id.clone()),
        _ => None,
    };
    let resumed = matches!(&edit, EditSession::Resume(_));
    let dropped_path = match &edit {
        EditSession::Drop { id, repo } => Workspace::get(cx)
            .sessions_in(scope)
            .iter()
            .find(|s| s.id == *id)
            .and_then(|s| {
                s.members
                    .iter()
                    .find(|m| m.repo == *repo && m.claims_path())
            })
            .map(|m| PathBuf::from(&m.path)),
        _ => None,
    };
    let ws = scope.workspace.clone();
    let core = crate::core(cx).clone();
    let done = crate::blocking::run(cx, move || {
        let set = match edit {
            EditSession::Adopt { name, paths } => sessions::adopt(&core, &ws, &name, &paths)?,
            EditSession::Rename { id, name } => {
                return sessions::rename(&core, &ws, &id, &name).map(|()| (None, None));
            }
            EditSession::AddExisting { id, path } => {
                sessions::add_existing(&core, &ws, &id, &path)?
            }
            EditSession::Archive(id) => sessions::archive(&core, &ws, &id)?,
            EditSession::Resume(id) => sessions::resume(&core, &ws, &id, false)?,
            EditSession::Drop { id, repo } => sessions::drop_member(&core, &ws, &id, &repo)?,
            EditSession::Assemble { .. } | EditSession::Tasks { .. } | EditSession::Delete(_) => {
                unreachable!("dispatched above")
            }
        };
        let dropped = dropped_path.map(|path| {
            let real = detached_core::os::real(&path);
            (path, real)
        });
        Ok((Some(set), dropped))
    });
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let (set, dropped) = done.await?;
            cx.update(|cx| {
                workset::publish(&scope, set.as_ref(), cx);
                if let Some(id) = archived {
                    // Its chats end, so their conversations move to the past ones.
                    let chats: Vec<_> = chat::all(&scope, cx)
                        .filter(|c| c.read(cx).owned_by(&scope.workspace, &id))
                        .cloned()
                        .collect();
                    for c in &chats {
                        chat::close(c, cx);
                    }
                    session::history_changed(cx);
                } else if let Some(root) = dropped {
                    chat::close_under(&scope, vec![root], cx);
                    session::history_changed(cx);
                } else if resumed {
                    session::history_changed(cx);
                }
            });
            Ok(Reply::Workset(WorksetReply::Saved(set)))
        },
    )
}

/// A host that predates the call drops the pipe on a request it cannot decode.
fn older_host(error: Error, remote: bool) -> Error {
    match error.to_string().as_str() {
        "call pipe closed" | "invalid call frame" if remote => Error::Other(
            "The host could not check the deletion. If it runs an older Detached, update it to delete archived sessions.".into(),
        ),
        _ => error,
    }
}

async fn stop_session_work(scope: &ScopeId, ws: &str, id: &str, cx: &mut AsyncApp) -> Result<()> {
    let paths: Vec<PathBuf> = cx.update(|cx| {
        Workspace::get(cx)
            .sessions_in(scope)
            .iter()
            .find(|s| s.id == id)
            .into_iter()
            .flat_map(|s| &s.members)
            .filter(|m| m.claims_path())
            .map(|m| PathBuf::from(&m.path))
            .collect()
    });
    let roots: Vec<(PathBuf, PathBuf)> = if paths.is_empty() {
        vec![]
    } else {
        cx.update(|cx| {
            crate::blocking::run(cx, move || {
                paths
                    .into_iter()
                    .map(|path| {
                        let real = detached_core::os::real(&path);
                        (path, real)
                    })
                    .collect()
            })
        })
        .await
    };
    let (mut closing, under) = cx.update(|cx| {
        let mut closing = Vec::new();
        let chats: Vec<_> = chat::all(scope, cx)
            .filter(|c| c.read(cx).owned_by(ws, id))
            .cloned()
            .collect();
        for c in &chats {
            closing.extend(c.read(cx).session_ids(cx));
            chat::close(c, cx);
        }
        (closing, chat::close_under_task(scope, roots.clone(), cx))
    });
    closing.extend(under.await);
    cx.update(|cx| {
        let live: Vec<_> = session::all(cx)
            .filter(|s| {
                let s = s.read(cx);
                s.who
                    .workset
                    .as_ref()
                    .is_some_and(|(w, i)| w == ws && i == id)
                    || roots.iter().any(|(r, real_r)| {
                        let p = Path::new(&s.spec.repo);
                        p.starts_with(r) || p.starts_with(real_r)
                    })
            })
            .collect();
        for s in live {
            if let Some(sid) = s.read(cx).id.clone() {
                closing.push(sid);
            }
            s.update(cx, |s, cx| s.end(cx));
        }
    });
    session::wait_closed(&closing, cx).await
}

/// Each session in turn: stops open work, removes clean worktrees and merged branches, then chats and record.
fn delete_sessions(scope: ScopeId, ids: Vec<String>, cx: &mut App) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let mut failed = None;
            for id in ids {
                let (ws, core) = (scope.workspace.clone(), core.clone());
                let step = async {
                    stop_session_work(&scope, &ws, &id, cx).await?;
                    let (w, i) = (ws.clone(), id.clone());
                    let left = cx
                        .update(|cx| {
                            Activity::global(cx).update(cx, |a, cx| {
                                a.run_op_in(
                                    scope.clone(),
                                    "",
                                    "Delete session",
                                    move |core, op, _| {
                                        core.op(op, |cancel| {
                                            sessions::delete_checkouts(core, &w, &i, cancel)
                                        })
                                    },
                                    cx,
                                )
                            })
                        })
                        .await?;
                    if left.keeps_record() {
                        return Ok(());
                    }
                    let chats = cx.update(|cx| chat::owned_by(&ws, &id, cx));
                    for (chat_id, provider, cwd) in chats {
                        let spec = Spec::new(provider, &cwd, Kind::Chat);
                        cx.update(|cx| session::delete(spec, chat_id, cx)).await?;
                    }
                    let (w, i) = (ws.clone(), id.clone());
                    cx.update(|cx| {
                        crate::blocking::run(cx, move || sessions::delete_record(&core, &w, &i))
                    })
                    .await
                };
                if let Err(e) = step.await {
                    let cancelled = matches!(e, Error::Cancelled);
                    failed.get_or_insert(e);
                    if cancelled {
                        break;
                    }
                }
            }
            cx.update(|cx| {
                workset::publish(&scope, None, cx);
                session::history_changed(cx);
            });
            failed.map_or(Ok(Reply::Workset(WorksetReply::Saved(None))), Err)
        },
    )
}

fn check_idle(scope: &ScopeId, id: &str, repos: Option<&[String]>, cx: &App) -> Result<()> {
    let set = Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| Error::Other("Session no longer exists".into()))?;
    if let Some(reason) = workset::blocker(scope, set, repos, cx) {
        return Err(Error::Other(format!("Refused: {reason}")));
    }
    Ok(())
}

pub(super) fn run(
    run: RunWorkset,
    tag: String,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let (repo, label) = match &run {
        RunWorkset::Create { requests, .. } => (
            requests.first().map(|r| r.repo.as_str()),
            "Provision worktree",
        ),
        RunWorkset::Add { request, .. } => (Some(request.repo.as_str()), "Provision worktree"),
        RunWorkset::Resume(id) => {
            let member = Workspace::get(cx)
                .sessions_in(scope)
                .iter()
                .find(|set| &set.id == id)
                .and_then(|set| set.members.iter().find(|m| !m.state.usable()));
            (
                Some(member.map_or("", |m| m.repo.as_str())),
                "Recreate worktrees",
            )
        }
        RunWorkset::Change {
            id,
            repos,
            action: Change::Remove { .. },
        } => {
            if let Err(e) = check_idle(scope, id, Some(repos), cx) {
                return Task::ready(Err(e));
            }
            (repos.first().map(String::as_str), "Remove worktree")
        }
        RunWorkset::Change { repos, .. } => {
            (repos.first().map(String::as_str), "Provision worktree")
        }
    };
    let Some(repo) = repo.map(str::to_owned) else {
        return Task::ready(Err(Error::Other("Select at least one repository".into())));
    };
    let expected_remove: Vec<(String, PathBuf)> = match &run {
        RunWorkset::Change {
            repos,
            action: Change::Remove { expected, .. },
            ..
        } => expected
            .iter()
            .filter(|m| repos.contains(&m.repo) && m.claims_path())
            .map(|m| (m.repo.clone(), PathBuf::from(&m.path)))
            .collect(),
        _ => vec![],
    };
    let is_resume = matches!(&run, RunWorkset::Resume(_));
    let ws = scope.workspace.clone();
    let done = Activity::global(cx).update(cx, |activity, cx| {
        activity.run_tagged(
            scope.clone(),
            (&repo, label),
            Some(tag),
            move |core, op, progress| {
                let outcome = core.op(op, |cancel| run_job(core, &ws, run, cancel, progress))?;
                let removed: Vec<_> = expected_remove
                    .into_iter()
                    .filter(|(repo, _)| {
                        outcome
                            .set
                            .members
                            .iter()
                            .find(|m| m.repo == *repo)
                            .is_none_or(|m| m.stage == sessions::Stage::Removed)
                    })
                    .map(|(_, path)| {
                        let real = detached_core::os::real(&path);
                        (path, real)
                    })
                    .collect();
                Ok((outcome, removed))
            },
            cx,
        )
    });
    let scope = scope.clone();
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let outcome = done.await;
            cx.update(|cx| {
                let saved = outcome.as_ref().ok().filter(|(r, _)| !r.discarded);
                workset::publish(&scope, saved.map(|(r, _)| &r.set), cx);
                if let Ok((_, removed)) = &outcome {
                    let refresh_history = !removed.is_empty() || is_resume;
                    chat::close_under(&scope, removed.clone(), cx);
                    if refresh_history {
                        session::history_changed(cx);
                    }
                }
            });
            outcome.map(|(outcome, _)| Reply::Workset(WorksetReply::Ran(outcome)))
        },
    )
}

fn run_job(
    core: &AppState,
    ws: &str,
    run: RunWorkset,
    cancel: &Cancel,
    progress: &(dyn Fn(&str) + Sync),
) -> Result<WorksetRun> {
    if cancel.load(Ordering::SeqCst) {
        return Err(Error::Cancelled);
    }
    let (mut set, repos, action) = match run {
        RunWorkset::Create {
            name,
            branch,
            requests,
        } => (
            sessions::begin(core, ws, &name, &branch, &requests)?,
            requests.into_iter().map(|r| r.repo).collect(),
            Change::Provision(None),
        ),
        RunWorkset::Add { id, request } => (
            sessions::begin_add(core, ws, &id, &request)?,
            vec![request.repo],
            Change::Provision(None),
        ),
        RunWorkset::Resume(id) => {
            let set = sessions::resume(core, ws, &id, true)?;
            let repos = set
                .members
                .iter()
                .filter(|m| m.stage == sessions::Stage::Removed)
                .map(|m| m.repo.clone())
                .collect();
            (set, repos, Change::Provision(None))
        }
        RunWorkset::Change { id, repos, action } => (sessions::get(core, ws, &id)?, repos, action),
    };
    let mut error = None;
    for repo in &repos {
        if cancel.load(Ordering::SeqCst) {
            break;
        }
        if repos.len() > 1 && matches!(action, Change::Remove { .. }) {
            progress(&format!("Working on {repo}"));
        }
        let job = Job {
            ws,
            id: &set.id,
            repo,
            cancel,
            progress,
        };
        let result = match &action {
            Change::Provision(branch) => sessions::provision(core, job, branch.as_deref()),
            Change::Remove {
                force,
                drop_member,
                expected,
            } => expected
                .iter()
                .find(|member| &member.repo == repo)
                .ok_or_else(|| Error::Other("Inspect the worktree before removing it".into()))
                .and_then(|member| {
                    sessions::remove_checked(core, job, *force, *drop_member, Some(member))
                }),
        };
        match result {
            Ok(next) => set = next,
            Err(e) => {
                error = Some(e.to_string());
                break;
            }
        }
    }
    let stopped = cancel.load(Ordering::SeqCst);
    if !stopped
        && error.is_none()
        && set.archived.is_some()
        && matches!(action, Change::Provision(_))
        && set.members.iter().all(|m| {
            m.stage != sessions::Stage::Removed
                && (!repos.contains(&m.repo) || m.stage == sessions::Stage::Ready)
        })
    {
        match sessions::resume(core, ws, &set.id, false) {
            Ok(open) => set = open,
            Err(e) => error = Some(e.to_string()),
        }
    }
    let discarded = set.draft && sessions::discard_draft(core, ws, &set.id)?;
    Ok(WorksetRun {
        set,
        discarded,
        stopped,
        error,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use detached_core::git::testutil::Sandbox;
    use detached_core::host::AssembleRepo;
    use gpui::TestAppContext;

    use super::*;
    use crate::invalidate;
    use crate::remote::{LinkState, Remote};
    use crate::wait_until;

    #[test]
    fn multi_repo_provisioning_progress_uses_names_and_branches() {
        let sb = Sandbox::new();
        let requests = ["api", "web"].map(|name| {
            let repo = sb.clone_pair(name).display().to_string();
            sb.state.add_folder(None, repo.clone()).unwrap();
            Request {
                repo,
                branch: format!("feature/{name}"),
                base: None,
            }
        });
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let status = Mutex::new(Vec::new());
        let created = run_job(
            &sb.state,
            &ws,
            RunWorkset::Create {
                name: "Feature".into(),
                branch: "feature/api".into(),
                requests: requests.into(),
            },
            &Cancel::default(),
            &|line| {
                if line.starts_with("Working on ") {
                    status.lock().unwrap().push(line.to_owned());
                }
            },
        )
        .unwrap();
        assert!(!created.discarded);
        assert_eq!(
            status.into_inner().unwrap(),
            [
                "Working on api · feature/api",
                "Working on web · feature/web"
            ]
        );
    }

    #[test]
    fn a_dropped_pipe_on_a_remote_delete_preview_says_to_update_the_host() {
        for text in ["call pipe closed", "invalid call frame"] {
            let error = older_host(Error::Other(text.into()), true);
            assert!(error.to_string().contains("update it"));
            assert_eq!(
                older_host(Error::Other(text.into()), false).to_string(),
                text
            );
        }
        let other = older_host(
            Error::Other("Only an archived session can be deleted".into()),
            true,
        );
        assert!(other.to_string().starts_with("Only an archived"));
    }

    #[gpui::test]
    fn deleting_sessions_deletes_their_chats_unless_a_worktree_stays(cx: &mut TestAppContext) {
        use detached_core::chat_index;

        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let codex = sb.path("codex");
        sb.state
            .env
            .write()
            .unwrap()
            .vars
            .push(("CODEX_HOME".into(), codex.display().to_string()));
        let mut seeded = vec![];
        for (n, name) in ["clean", "dirty"].into_iter().enumerate() {
            let tree = sb.path(name);
            sb.git(
                &repo,
                &["worktree", "add", "-b", name, &tree.display().to_string()],
            );
            let set = sessions::adopt(&sb.state, &ws, name, &[tree.display().to_string()]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            let cwd = sessions::chat_root(&sb.state, &ws, &set.id)
                .unwrap()
                .join("first");
            std::fs::create_dir_all(&cwd).unwrap();
            let cwd = cwd.display().to_string();
            let id = format!("00000000-0000-0000-0000-{:012}", n + 1);
            let archived = codex.join("archived_sessions");
            std::fs::create_dir_all(&archived).unwrap();
            std::fs::write(
                archived.join(format!("rollout-2026-11-23T12-00-00-{id}.jsonl")),
                "{}\n",
            )
            .unwrap();
            chat_index::created_in(&sb.state, &id, "codex", Some(&cwd)).unwrap();
            let home = chat_index::Home {
                workspace: ws.clone(),
                session: set.id.clone(),
                ..Default::default()
            };
            chat_index::place(&sb.state, &id, &cwd, home).unwrap();
            seeded.push((set.id, id, tree));
        }
        std::fs::write(seeded[1].2.join("draft"), "keep").unwrap();
        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        wait_until(cx, |cx| {
            Workspace::get(cx)
                .sessions()
                .iter()
                .filter(|s| s.archived.is_some())
                .count()
                == 2
                && !chat::owned_by(&ws, &seeded[0].0, cx).is_empty()
        });
        let scope = cx.read(|cx| Workspace::get(cx).scope().clone());
        let ids = seeded.iter().map(|s| s.0.clone()).collect();
        cx.foreground_executor()
            .block_test(cx.read(|cx| scope.edit_session(cx, EditSession::Delete(ids))))
            .unwrap();
        let index = chat_index::index(&state);
        assert!(sessions::get(&state, &ws, &seeded[0].0).is_err());
        assert!(index[&seeded[0].1].owner.is_none());
        assert!(sessions::get(&state, &ws, &seeded[1].0).is_ok());
        assert!(index[&seeded[1].1].owner.is_some());
        assert!(seeded[1].2.join("draft").exists());
    }

    #[gpui::test]
    fn remote_assembly_rechecks_the_preview_and_publishes_in_its_own_workspace(
        cx: &mut TestAppContext,
    ) {
        let _client = crate::boot(cx);
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api").display().to_string();
        sb.state.add_folder(None, repo.clone()).unwrap();
        let home = sb.state.get_settings().workspaces[0].id.clone();
        let (_, set) = sessions::new_mission(&sb.state, Some(&home)).unwrap();
        let other = sb.state.save_workspace("Other".into(), None).unwrap();
        let Sandbox { dir: _host, state } = sb;
        let mut host = cx.new_app();
        host.update(|cx| crate::init(Arc::new(state), cx));
        wait_until(&mut host, |cx| !invalidate::rescanning(cx));
        host.update(|cx| Workspace::global(cx).update(cx, |w, cx| w.switch(other.clone(), cx)));
        wait_until(&mut host, |cx| {
            Workspace::get(cx).id() == Some(other.as_str())
        });
        let remote =
            host.read(|server| cx.update(|cx| Remote::loopback("home".into(), home, server, cx)));
        wait_until(cx, |cx| remote.read(cx).state() == &LinkState::Online);
        let scope = cx.read(|cx| remote.read(cx).scope().clone());
        let executor = cx.foreground_executor().clone();
        let repo = executor
            .block_test(cx.read(|cx| scope.assembly_repositories(cx)))
            .unwrap()
            .remove(0)
            .path;
        let act = AssembleAct {
            branch: Some("feature/remote".into()),
            repos: vec![AssembleRepo {
                repo,
                branch: None,
                base: None,
            }],
            scope: None,
        };
        let preview = |cx: &TestAppContext| {
            executor
                .block_test(cx.read(|cx| scope.preview_assembly(cx, set.id.clone(), act.clone())))
                .unwrap()
        };
        let assemble = |cx: &TestAppContext, approved| {
            executor.block_test(cx.read(|cx| {
                scope.edit_session(
                    cx,
                    EditSession::Assemble {
                        id: set.id.clone(),
                        act: act.clone(),
                        approved,
                    },
                )
            }))
        };
        let original = preview(cx);
        executor
            .block_test(cx.read(|cx| {
                scope.edit_session(
                    cx,
                    EditSession::Rename {
                        id: set.id.clone(),
                        name: "Named on host".into(),
                    },
                )
            }))
            .unwrap();
        assert!(
            assemble(cx, original)
                .unwrap_err()
                .to_string()
                .contains("plan changed")
        );
        let assembled = assemble(cx, preview(cx)).unwrap().unwrap();
        assert_eq!(assembled.name, "Named on host");
        assert!(assembled.members[0].state.usable());
        assert!(Path::new(&assembled.members[0].path).is_dir());
        wait_until(cx, |cx| {
            Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .any(|s| s.id == set.id && s.listed())
        });
        let archive = || cx.read(|cx| scope.edit_session(cx, EditSession::Archive(set.id.clone())));
        #[cfg(unix)]
        {
            use detached_core::proc::pty::CommandBuilder;

            let ptys = host.read(crate::pty::Ptys::get);
            ptys.set_emulator(|_| {
                Ok(crate::pty::Emulator {
                    change: Box::new(|_| {}),
                    snapshot: None,
                })
            });
            let registry = ptys.clone();
            let workspace = scope.id().workspace.clone();
            let cwd = Path::new(&assembled.members[0].path).to_path_buf();
            let launch = host.read(|cx| {
                crate::blocking::run(cx, move || {
                    let mut cmd = CommandBuilder::new("/bin/sh");
                    cmd.args(["-c", "read line"]);
                    registry.open_shell(workspace, cwd, Some(cmd), None)
                })
            });
            let pty = executor.block_test(launch).unwrap();
            assert!(
                executor
                    .block_test(archive())
                    .unwrap_err()
                    .to_string()
                    .contains("a shell is open")
            );
            ptys.close(&scope.id().workspace, pty).unwrap();
        }
        host.update(|cx| {
            workset::register_shell_blocker(cx, |paths, _| {
                paths.first().map(|path| (*path).to_owned())
            })
        });
        assert!(
            executor
                .block_test(archive())
                .unwrap_err()
                .to_string()
                .contains("a shell is open")
        );
        host.read(|cx| assert_eq!(Workspace::get(cx).id(), Some(other.as_str())));
    }

    #[gpui::test]
    fn failed_worktree_removal_keeps_its_live_chat_open(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let wt = sb.path("dirty-wt");
        let wt_str = wt.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "dirty-branch", &wt_str]);
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let set = sessions::adopt(&sb.state, &ws, "Dirty", std::slice::from_ref(&wt_str)).unwrap();
        std::fs::write(wt.join("untracked.txt"), "wip").unwrap();

        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        let scope = Scope::local(ws.clone());
        crate::wait_until(cx, |cx| {
            Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .any(|s| s.id == set.id)
        });
        let expected = set.members.clone();
        let live =
            cx.update(|cx| chat::local(ws.clone(), set.id.clone(), wt_str.clone(), 0, vec![], cx));
        let run = cx.update(|cx| {
            scope.run_workset(
                cx,
                format!("workset.{}", set.id),
                RunWorkset::Change {
                    id: set.id.clone(),
                    repos: vec![expected[0].repo.clone()],
                    action: Change::Remove {
                        force: false,
                        drop_member: false,
                        expected,
                    },
                },
            )
        });
        let outcome = cx.foreground_executor().block_test(run).unwrap();
        assert!(outcome.set.members[0].error.is_some());
        assert_ne!(outcome.set.members[0].stage, sessions::Stage::Removed);
        cx.read(|cx| {
            assert!(
                chat::find(scope.id(), &set.id, &wt_str, 0, cx).is_some_and(|c| c == live),
                "failed removal must keep live chat open"
            );
        });
    }

    #[gpui::test]
    fn deleting_sessions_stops_open_chats_and_worktree_chats(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let repo_str = repo.display().to_string();
        sb.state.add_folder(None, repo_str.clone()).unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let tree = sb.path("clean-wt");
        let tree_str = tree.display().to_string();
        sb.git(&repo, &["worktree", "add", "-qb", "clean-wt", &tree_str]);
        let set =
            sessions::adopt(&sb.state, &ws, "Clean", std::slice::from_ref(&tree_str)).unwrap();
        sessions::archive(&sb.state, &ws, &set.id).unwrap();

        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let scope = Scope::local(ws.clone());
        wait_until(cx, |cx| {
            Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .any(|s| s.id == set.id && s.archived.is_some())
        });

        let _owned = cx
            .update(|cx| chat::local(ws.clone(), set.id.clone(), repo_str.clone(), 0, vec![], cx));
        let _worktree = cx.update(|cx| {
            chat::local(
                ws.clone(),
                sessions::MAIN.into(),
                tree_str.clone(),
                1,
                vec![],
                cx,
            )
        });
        let keep = cx.update(|cx| {
            chat::local(
                ws.clone(),
                sessions::MAIN.into(),
                repo_str.clone(),
                2,
                vec![],
                cx,
            )
        });

        cx.foreground_executor()
            .block_test(
                cx.read(|cx| scope.edit_session(cx, EditSession::Delete(vec![set.id.clone()]))),
            )
            .unwrap();

        assert!(sessions::get(&state, &ws, &set.id).is_err());
        assert!(!tree.exists());
        cx.read(|cx| {
            assert!(chat::find(scope.id(), &set.id, &repo_str, 0, cx).is_none());
            assert!(chat::find(scope.id(), sessions::MAIN, &tree_str, 1, cx).is_none());
            assert!(
                chat::find(scope.id(), sessions::MAIN, &repo_str, 2, cx).is_some_and(|c| c == keep)
            );
        });
    }

    #[gpui::test]
    fn cancelling_delete_sessions_stops_the_batch(cx: &mut TestAppContext) {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        sb.state
            .add_folder(None, repo.display().to_string())
            .unwrap();
        let ws = sb.state.get_settings().workspaces[0].id.clone();
        let mut seeded = vec![];
        for name in ["first", "second"] {
            let tree = sb.path(name);
            let tree_str = tree.display().to_string();
            sb.git(&repo, &["worktree", "add", "-qb", name, &tree_str]);
            let set = sessions::adopt(&sb.state, &ws, name, &[tree_str]).unwrap();
            sessions::archive(&sb.state, &ws, &set.id).unwrap();
            seeded.push((set.id, tree));
        }

        let state = Arc::new(sb.state);
        let _dir = sb.dir;
        cx.update(|cx| crate::init(state.clone(), cx));
        wait_until(cx, |cx| !invalidate::rescanning(cx));
        let scope = Scope::local(ws.clone());
        wait_until(cx, |cx| {
            Workspace::get(cx)
                .sessions_in(scope.id())
                .iter()
                .filter(|s| s.archived.is_some())
                .count()
                == 2
        });

        let lock = std::fs::File::options()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(state.config_dir.join(".sessions.lock"))
            .unwrap();
        lock.lock().unwrap();

        let ids = seeded.iter().map(|(id, _)| id.clone()).collect();
        let deleting = cx.read(|cx| scope.edit_session(cx, EditSession::Delete(ids)));
        wait_until(cx, |cx| {
            Activity::global(cx)
                .read(cx)
                .ops_in(scope.id())
                .any(|op| op.label == "Delete session")
        });
        let op = cx.read(|cx| {
            Activity::global(cx)
                .read(cx)
                .ops_in(scope.id())
                .find(|op| op.label == "Delete session")
                .unwrap()
                .id
        });
        cx.update(|cx| Activity::cancel_op(op, cx));
        drop(lock);

        assert!(matches!(
            cx.foreground_executor().block_test(deleting),
            Err(Error::Cancelled)
        ));
        for (id, tree) in &seeded {
            assert!(sessions::get(&state, &ws, id).is_ok());
            assert!(tree.is_dir());
        }
    }
}
