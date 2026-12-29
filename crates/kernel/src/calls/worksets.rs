mod delete;

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use detached_core::api::{self, SessionBase};
use detached_core::error::{Error, Result};
use detached_core::git::worktree::{Cleanup, Preview, check_branch};
use detached_core::host::AssembleAct;
use detached_core::said::Refusal;
use detached_core::sessions::finish;
use detached_core::sessions::ledger::{self, Line};
use detached_core::sessions::tasks::{self, Edit as TaskEdit};
use detached_core::sessions::{
    self, Assembly, Beginning, Candidate, Job, Member, Overlap, Plan, Planned, Request, Workset,
};
use detached_core::state::{AppState, Cancel};
use detached_core::types::{CommitSummary, RepoInfo};
use detached_core::usage::{Period, Report};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::activity::Activity;
use crate::session::resources::Load;
use crate::workset::{self, Change, Except};
use crate::workspace::Workspace;
use crate::{chat, session};

type Inspection<T> = std::result::Result<T, String>;
pub type InspectWorktrees = Vec<(Member, Inspection<Cleanup>)>;

#[derive(Serialize, Deserialize)]
pub struct ProvisionPreview {
    pub shared: Inspection<()>,
    pub rows: Vec<std::result::Result<Preview, Refusal>>,
}

#[derive(Serialize, Deserialize)]
pub enum WorksetQuery {
    Candidates,
    Preview {
        shared: Option<(String, String)>,
        requests: Vec<Request>,
    },
    Inspect(String),
    InspectTree {
        repo: String,
        path: String,
    },
    DeletePreview(Vec<String>),
    Overlaps {
        session: String,
        repos: Vec<String>,
    },
    Compare(Box<Member>),
    /// The phone app sends it: the commits of a checkout over `base`.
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
    Ledger,
    Usage(Period),
    /// The models its agents have worked with.
    Models,
    /// What a mission would start with.
    Plan(Beginning),
    /// What the agents of a mission use.
    Load(String),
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
    EraseLine(String),
}

#[derive(Serialize, Deserialize)]
pub enum RunWorkset {
    /// The phone app sends it, for a mission with repositories chosen by hand.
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
    /// Branches with work of tasks that was not brought in.
    #[serde(default)]
    pub kept: Vec<String>,
}

#[derive(Serialize, Deserialize)]
pub(crate) enum WorksetReply {
    Candidates(Vec<Candidate>),
    Preview(ProvisionPreview),
    Inspected(InspectWorktrees),
    TreeInspected(Box<Cleanup>),
    Deletions(Vec<Plan>),
    Overlaps(Vec<Overlap>),
    Compared(SessionBase),
    Commits(Vec<CommitSummary>),
    AssemblyRepositories(Vec<RepoInfo>),
    AssemblyPreview(Assembly),
    Saved(Option<Workset>),
    Ran(WorksetRun),
    Tasks(#[serde(deserialize_with = "lists")] workset::tasks::Tasks),
    FinishDraft(finish::Summary),
    Ledger(Vec<Line>),
    Usage(Box<Report>),
    Models(Vec<String>),
    Plan(Planned),
    Load(Load),
}

/// A 0.10 host sends bare tasks.
fn lists<'de, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<workset::tasks::Tasks, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Sent {
        Tasks(Vec<tasks::Task>),
        List(Box<tasks::List>),
    }
    let sent = std::collections::BTreeMap::<String, Sent>::deserialize(d)?;
    let list = |sent| match sent {
        Sent::Tasks(tasks) => tasks.into(),
        Sent::List(list) => *list,
    };
    Ok(sent
        .into_iter()
        .map(|(id, sent)| (id, list(sent)))
        .collect())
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

    /// What goes with the worktree `path` of `repo`; none from an older host, which cannot tell.
    pub fn inspect_worktree(
        &self,
        cx: &App,
        repo: String,
        path: String,
    ) -> Task<Result<Option<Cleanup>>> {
        if self.is_older() {
            return Task::ready(Ok(None));
        }
        let query = WorksetQuery::InspectTree { repo, path };
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::TreeInspected(tree) => Some(Some(*tree)),
            _ => None,
        })
    }

    pub fn preview_delete(&self, cx: &App, ids: Vec<String>) -> Task<Result<Vec<Plan>>> {
        self.workset_query(cx, WorksetQuery::DeletePreview(ids), |reply| match reply {
            WorksetReply::Deletions(plans) => Some(plans),
            _ => None,
        })
    }

    /// Every mission of the machine, deleted ones included, whatever the workspace.
    pub fn ledger(&self, cx: &App) -> Task<Result<Vec<Line>>> {
        self.workset_query(cx, WorksetQuery::Ledger, |reply| match reply {
            WorksetReply::Ledger(lines) => Some(lines),
            _ => None,
        })
    }

    pub fn usage(&self, cx: &App, mut period: Period) -> Task<Result<Report>> {
        // "Today" is that of the one who asks, wherever the machine stands.
        if !self.id.is_local()
            && let Some((start_ms, end_ms)) = period.bounds(detached_core::os::now_ms() as i64)
        {
            period = Period::Custom { start_ms, end_ms };
        }
        self.workset_query(cx, WorksetQuery::Usage(period), |reply| match reply {
            WorksetReply::Usage(report) => Some(*report),
            _ => None,
        })
    }

    pub fn seen_models(&self, cx: &App) -> Task<Result<Vec<String>>> {
        self.workset_query(cx, WorksetQuery::Models, |reply| match reply {
            WorksetReply::Models(models) => Some(models),
            _ => None,
        })
    }

    pub fn plan_beginning(&self, cx: &App, start: Beginning) -> Task<Result<Planned>> {
        self.workset_query(cx, WorksetQuery::Plan(start), |reply| match reply {
            WorksetReply::Plan(plan) => Some(plan),
            _ => None,
        })
    }

    pub(crate) fn mission_load(&self, cx: &App, id: String) -> Task<Result<Load>> {
        self.workset_query(cx, WorksetQuery::Load(id), |reply| match reply {
            WorksetReply::Load(load) => Some(load),
            _ => None,
        })
    }

    pub(crate) fn workset_overlaps(
        &self,
        cx: &App,
        session: String,
        repos: Vec<String>,
    ) -> Task<Result<Vec<Overlap>>> {
        let query = WorksetQuery::Overlaps { session, repos };
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::Overlaps(rows) => Some(rows),
            _ => None,
        })
    }

    pub(crate) fn compare_workset_base(
        &self,
        cx: &App,
        member: Member,
    ) -> Task<Result<SessionBase>> {
        let query = WorksetQuery::Compare(Box::new(member));
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::Compared(base) => Some(base),
            _ => None,
        })
    }

    pub fn assembly_repositories(&self, cx: &App) -> Task<Result<Vec<RepoInfo>>> {
        let query = WorksetQuery::AssemblyRepositories;
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::AssemblyRepositories(rows) => Some(rows),
            _ => None,
        })
    }

    pub fn preview_assembly(
        &self,
        cx: &App,
        id: String,
        act: AssembleAct,
    ) -> Task<Result<Assembly>> {
        let query = WorksetQuery::PreviewAssembly { id, act };
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::AssemblyPreview(plan) => Some(plan),
            _ => None,
        })
    }

    pub(crate) fn session_tasks(&self, cx: &App) -> Task<Result<workset::tasks::Tasks>> {
        self.workset_query(cx, WorksetQuery::Tasks, |reply| match reply {
            WorksetReply::Tasks(tasks) => Some(tasks),
            _ => None,
        })
    }

    pub fn finish_draft(&self, cx: &App, session: String) -> Task<Result<finish::Summary>> {
        let query = WorksetQuery::FinishDraft(session);
        self.workset_query(cx, query, |reply| match reply {
            WorksetReply::FinishDraft(summary) => Some(summary),
            _ => None,
        })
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
        WorksetQuery::Ledger => WorksetReply::Ledger(ledger::lines(core)?),
        WorksetQuery::Usage(period) => {
            WorksetReply::Usage(Box::new(detached_core::usage::report(core, period)?))
        }
        WorksetQuery::Models => WorksetReply::Models(detached_core::usage::seen_models(core)?),
        WorksetQuery::Plan(start) => {
            WorksetReply::Plan(sessions::plan_beginning(core, ws, &start)?)
        }
        WorksetQuery::Load(_) => return Err(invalid()),
        WorksetQuery::Candidates => WorksetReply::Candidates(sessions::candidates(core, ws)?),
        WorksetQuery::Preview { shared, requests } => WorksetReply::Preview(ProvisionPreview {
            shared: shared.map_or(Ok(()), |(repo, branch)| {
                check_branch(core, Path::new(&repo), &branch).map_err(|e| e.to_string())
            }),
            rows: requests
                .iter()
                .map(|request| sessions::preview(core, ws, request).map_err(Refusal::from))
                .collect(),
        }),
        WorksetQuery::Inspect(id) => WorksetReply::Inspected(
            sessions::cleanup_preview(core, ws, &id)?
                .into_iter()
                .map(|(m, p)| (m, p.map_err(|e| e.to_string())))
                .collect(),
        ),
        WorksetQuery::InspectTree { repo, path } => {
            let lost = api::inspect_worktree(core, &repo, &path)?;
            WorksetReply::TreeInspected(Box::new(lost))
        }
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
    };
    Ok(Reply::Workset(reply))
}

/// Archive and Delete stop the mission's agents first; other work refuses them.
pub(super) fn edit(edit: EditSession, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    let ids = match &edit {
        EditSession::Archive(id) => vec![id.clone()],
        EditSession::Delete(ids) => ids.clone(),
        _ => return apply(edit, scope, cx),
    };
    let scope = scope.clone();
    let idle = {
        let (scope, ids) = (scope.clone(), ids.clone());
        move |except, cx: &App| {
            (ids.iter()).try_for_each(|id| check_idle(&scope, id, None, except, cx))
        }
    };
    if let Err(e) = idle(Except::Agents, cx) {
        return Task::ready(Err(e));
    }
    if idle(Except::Nothing, cx).is_ok() {
        return apply(edit, &scope, cx);
    }
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            for id in &ids {
                workset::stop_agents(&scope, id, cx).await;
            }
            let done = cx.update(|cx| match idle(Except::Nothing, cx) {
                Ok(()) => apply(edit, &scope, cx),
                Err(e) => Task::ready(Err(e)),
            });
            done.await
        },
    )
}

fn apply(edit: EditSession, scope: &ScopeId, cx: &mut App) -> Task<Result<Reply>> {
    if let EditSession::Drop { id, repo } = &edit {
        let repo = Some(std::slice::from_ref(repo));
        if let Err(e) = check_idle(scope, id, repo, Except::Nothing, cx) {
            return Task::ready(Err(e));
        }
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
        return delete::delete_sessions(scope.clone(), ids, cx);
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
    let past_changed = matches!(&edit, EditSession::Resume(_) | EditSession::EraseLine(_));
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
            EditSession::EraseLine(id) => {
                return ledger::erase(&core, &id).map(|()| (None, None));
            }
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
                    let ws = scope.workspace.clone();
                    crate::pty::close_where(cx, move |place| {
                        place.workspace == ws && place.session.as_ref() == Some(&id)
                    });
                    session::history_changed(cx);
                } else if let Some(root) = dropped {
                    chat::close_under(&scope, vec![root], cx);
                    session::history_changed(cx);
                } else if past_changed {
                    session::history_changed(cx);
                }
            });
            Ok(Reply::Workset(WorksetReply::Saved(set)))
        },
    )
}

fn check_idle(
    scope: &ScopeId,
    id: &str,
    repos: Option<&[String]>,
    except: Except,
    cx: &App,
) -> Result<()> {
    let set = Workspace::get(cx)
        .sessions_in(scope)
        .iter()
        .find(|s| s.id == id)
        .ok_or_else(|| Error::Other("Session no longer exists".into()))?;
    if let Some(reason) = workset::blocker(scope, set, repos, except, cx) {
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
            if let Err(e) = check_idle(scope, id, Some(repos), Except::Nothing, cx) {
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
    let (mut error, mut kept) = (None, vec![]);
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
            Change::Provision(branch) => {
                sessions::provision(core, job, branch.as_deref()).map(|set| (set, vec![]))
            }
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
            Ok((next, stay)) => {
                set = next;
                kept.extend(stay);
            }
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
        kept,
    })
}

#[cfg(test)]
mod tests;
