use std::collections::HashSet;

use detached_core::error::{Error, Result};
use detached_core::said::Setup;
use detached_core::state::AppState;
use detached_core::types::{
    CommitSummary, CreateMr, FileChange, Hunk, JobAction, JobLogChunk, MergeRequest, MrAction,
    MrFilter, NewMr, Pipeline, PipelineAction, Project, Provider, RunPipeline, Side, Stage, Thread,
    Workflow,
};
use detached_core::{api, forge};
use futures::channel::oneshot;
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, ScopeId, invalid};
use crate::activity::Activity;
use crate::blocking;
use crate::doc::DiffDoc;
use crate::forge::{Listed, setup_problem};
use crate::invalidate;
use crate::resource::On;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeRead {
    Mrs(MrFilter),
    CurrentMr,
    Mr(u64),
    Pipelines {
        mr: Option<u64>,
        all: bool,
    },
    PipelineHosts,
    DefaultBranch,
    Jobs {
        project: Project,
        pipeline: u64,
    },
    Log {
        project: Project,
        job: u64,
        offset: u64,
    },
    NewMr,
    RunOptions(Option<Project>),
    NeedsMrFetch {
        base: String,
        head: String,
    },
    Comparison {
        mr: Box<MergeRequest>,
        head: String,
    },
    Hunks(DiffDoc),
}

impl ForgeRead {
    /// Whether the forge answers it, and not the repository on disk.
    pub(super) fn asks(&self) -> bool {
        match self {
            Self::PipelineHosts | Self::NeedsMrFetch { .. } | Self::Hunks(_) => false,
            Self::Comparison { mr, head } => *head != mr.head_sha,
            _ => true,
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeView {
    Mrs(Listed),
    CurrentMr(Option<MergeRequest>),
    Mr(MrDetail),
    Pipelines(Vec<Pipeline>),
    PipelineHosts(PipelineHosts),
    DefaultBranch(Option<String>),
    Jobs(Vec<Stage>),
    Log(JobLogChunk),
    NewMr(std::result::Result<NewMr, String>),
    RunOptions(Option<PipelineRunOptions>),
    NeedsMrFetch(bool),
    Comparison(MrComparison, Option<MergeRequest>),
    Hunks(Vec<Hunk>),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeEdit {
    Review {
        project: Project,
        number: u64,
        action: MrAction,
    },
    Run(RunPipeline),
    Pipeline {
        project: Project,
        id: u64,
        action: PipelineAction,
    },
    Job {
        project: Project,
        id: u64,
        action: JobAction,
    },
}

#[derive(Clone, Serialize, Deserialize)]
pub struct MrDetail {
    pub mr: MergeRequest,
    pub threads: Vec<Thread>,
}

#[derive(Serialize, Deserialize)]
pub struct PipelineHosts {
    pub github: HashSet<String>,
    pub setup: Option<Setup>,
}

#[derive(Serialize, Deserialize)]
pub struct PipelineRunOptions {
    pub project: Project,
    pub github: bool,
    pub workflows: Vec<Workflow>,
}

#[derive(Serialize, Deserialize)]
pub struct MrComparison {
    pub base: String,
    #[serde(default)]
    pub start: String,
    pub head: String,
    pub moved: bool,
    pub commits: Vec<CommitSummary>,
    pub files: Vec<FileChange>,
}

impl Scope {
    pub fn forge_read<T: 'static>(
        &self,
        cx: &App,
        repo: String,
        read: ForgeRead,
        view: impl FnOnce(ForgeView) -> Option<T> + 'static,
    ) -> Task<Result<T>> {
        self.query(cx, Call::Forge { repo, read }, |reply| match reply {
            Reply::Forge(reply) => view(*reply).ok_or_else(invalid),
            _ => Err(invalid()),
        })
    }

    pub fn pipeline_jobs(
        &self,
        cx: &App,
        repo: String,
        project: Project,
        pipeline: u64,
    ) -> Task<Result<Vec<Stage>>> {
        self.forge_read(
            cx,
            repo,
            ForgeRead::Jobs { project, pipeline },
            |view| match view {
                ForgeView::Jobs(stages) => Some(stages),
                _ => None,
            },
        )
    }

    pub fn job_log(
        &self,
        cx: &App,
        repo: String,
        project: Project,
        job: u64,
        offset: u64,
    ) -> Task<Result<JobLogChunk>> {
        self.forge_read(
            cx,
            repo,
            ForgeRead::Log {
                project,
                job,
                offset,
            },
            |view| match view {
                ForgeView::Log(chunk) => Some(chunk),
                _ => None,
            },
        )
    }

    pub fn create_mr(
        &self,
        cx: &App,
        repo: String,
        input: CreateMr,
        source: NewMr,
    ) -> Task<Result<MergeRequest>> {
        self.edit(
            cx,
            Call::CreateMr {
                repo,
                input,
                source: Box::new(source),
            },
            |reply| match reply {
                Reply::MrCreated(mr) => Ok(*mr),
                _ => Err(invalid()),
            },
        )
    }

    pub fn edit_forge(&self, cx: &App, repo: String, edit: ForgeEdit) -> Task<Result<()>> {
        self.edit(cx, Call::EditForge { repo, edit }, |reply| match reply {
            Reply::Written => Ok(()),
            _ => Err(invalid()),
        })
    }

    pub fn mr_comparison(
        &self,
        cx: &App,
        repo: String,
        mr: MergeRequest,
        fetch_missing: bool,
    ) -> Task<Result<(MrComparison, Option<MergeRequest>)>> {
        let scope = self.clone();
        crate::spawn_or(
            cx,
            || Err(crate::app_closed()),
            async move |cx| {
                let mut head = mr.head_sha.clone();
                if fetch_missing {
                    let read = ForgeRead::NeedsMrFetch {
                        base: mr.base_sha.clone(),
                        head: head.clone(),
                    };
                    let missing = cx
                        .update(|cx| {
                            scope.forge_read(cx, repo.clone(), read, |view| match view {
                                ForgeView::NeedsMrFetch(missing) => Some(missing),
                                _ => None,
                            })
                        })
                        .await?;
                    if missing {
                        let (tx, rx) = oneshot::channel();
                        cx.update(|cx| {
                            let call = Call::FetchMr {
                                repo: repo.clone(),
                                project: mr.target_project.clone(),
                                number: mr.number,
                            };
                            let done = scope.edit(cx, call, |reply| match reply {
                                Reply::MrFetched(head) => Ok(head),
                                _ => Err(invalid()),
                            });
                            // The fetch can outlive the tab that started it.
                            cx.spawn(async move |_| _ = tx.send(done.await)).detach();
                        });
                        head = rx.await.map_err(|_| Error::Cancelled)??;
                    }
                }
                cx.update(|cx| {
                    let read = ForgeRead::Comparison {
                        mr: Box::new(mr),
                        head,
                    };
                    scope.forge_read(cx, repo, read, |view| match view {
                        ForgeView::Comparison(ready, reloaded) => Some((ready, reloaded)),
                        _ => None,
                    })
                })
                .await
            },
        )
    }
}

pub(super) fn read(core: &AppState, repo: &str, read: ForgeRead) -> Result<Reply> {
    let view = match read {
        ForgeRead::Mrs(filter) => {
            ForgeView::Mrs(match setup_problem(&api::forge_hosts(core, repo)?) {
                Some(problem) => Listed::Setup(problem),
                None => Listed::Mrs(api::list_mrs(core, repo, filter)?),
            })
        }
        ForgeRead::CurrentMr => ForgeView::CurrentMr(api::current_mr(core, repo)?),
        ForgeRead::Mr(number) => ForgeView::Mr(MrDetail {
            mr: api::get_mr(core, repo, number)?,
            threads: api::mr_threads(core, repo, number)?,
        }),
        ForgeRead::Pipelines { mr, all } => ForgeView::Pipelines(match mr {
            Some(number) => api::mr_pipelines(core, repo, number)?,
            None => api::list_pipelines(core, repo, all)?,
        }),
        ForgeRead::PipelineHosts => ForgeView::PipelineHosts(pipeline_hosts(core, repo)?),
        ForgeRead::DefaultBranch => {
            ForgeView::DefaultBranch(forge::default_branch(core, std::path::Path::new(repo)))
        }
        ForgeRead::Jobs { project, pipeline } => {
            ForgeView::Jobs(api::pipeline_jobs(core, repo, &project, pipeline)?)
        }
        ForgeRead::Log {
            project,
            job,
            offset,
        } => ForgeView::Log(api::job_log_page(core, repo, &project, job, offset)?),
        ForgeRead::NewMr => ForgeView::NewMr(match setup_problem(&api::forge_hosts(core, repo)?) {
            Some(hint) => Err(hint.into()),
            None => Ok(api::new_mr(core, repo)?),
        }),
        ForgeRead::RunOptions(project) => ForgeView::RunOptions(run_options(core, repo, project)?),
        ForgeRead::NeedsMrFetch { base, head } => {
            ForgeView::NeedsMrFetch(api::merge_base(core, repo, &base, &head).is_err())
        }
        ForgeRead::Comparison { mr, head } => comparison(core, repo, &mr, head)?,
        ForgeRead::Hunks(doc) => {
            let (Side::Rev { rev: base }, Side::Rev { rev: head }) = (doc.left, doc.right) else {
                return Err(invalid());
            };
            ForgeView::Hunks(api::hunk_ranges(
                core,
                repo,
                &base,
                &head,
                &doc.path,
                doc.orig_path.as_deref(),
            )?)
        }
    };
    Ok(Reply::Forge(Box::new(view)))
}

fn run_options(
    core: &AppState,
    repo: &str,
    project: Option<Project>,
) -> Result<Option<PipelineRunOptions>> {
    let hosts = pipeline_hosts(core, repo)?;
    let project = match project {
        Some(project) => project,
        None if hosts.setup.is_some() => return Ok(None),
        None => api::pipeline_project(core, repo)?,
    };
    let github = hosts.github.contains(&project.host);
    let workflows = if github {
        api::workflows(core, repo, &project)?
    } else {
        vec![]
    };
    Ok(Some(PipelineRunOptions {
        project,
        github,
        workflows,
    }))
}

fn pipeline_hosts(core: &AppState, repo: &str) -> Result<PipelineHosts> {
    let ids: HashSet<_> = api::list_accounts(core)?
        .into_iter()
        .filter(|a| matches!(a.provider, Provider::Github | Provider::GithubEnterprise))
        .map(|a| a.id)
        .collect();
    let hosts = api::forge_hosts(core, repo)?;
    let setup = setup_problem(&hosts);
    let github = hosts
        .hosts
        .into_iter()
        .filter(|h| h.account_id.as_ref().is_some_and(|id| ids.contains(id)))
        .map(|h| h.host)
        .collect();
    Ok(PipelineHosts { github, setup })
}

fn comparison(core: &AppState, repo: &str, mr: &MergeRequest, head: String) -> Result<ForgeView> {
    let reloaded = (head != mr.head_sha)
        .then(|| api::get_mr(core, repo, mr.number))
        .transpose()?;
    let mr = reloaded.as_ref().unwrap_or(mr);
    let base = match mr.provider {
        Provider::Gitlab | Provider::GitlabSelfHosted => mr.base_sha.clone(),
        _ => api::merge_base(core, repo, &mr.base_sha, &head)?,
    };
    let commits = api::range_log(core, repo, &base, &head)?;
    let rev = |rev: &String| Side::Rev { rev: rev.clone() };
    let mut files = api::list_changes(core, repo, &rev(&base), &rev(&head))?;
    files.sort_by_cached_key(|f| (f.path.to_lowercase(), f.path.clone()));
    let moved = head != mr.head_sha;
    Ok(ForgeView::Comparison(
        MrComparison {
            base,
            start: mr.start_sha.clone(),
            head,
            moved,
            commits,
            files,
        },
        reloaded,
    ))
}

pub(super) fn create(
    repo: String,
    input: CreateMr,
    source: NewMr,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let (path, scope) = (repo.clone(), scope.clone());
    let done = blocking::run(cx, move || {
        api::create_mr_from(&core, &path, &input, &source)
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                if let Ok(mr) = &result {
                    crate::hooks::mr_opened(&scope.workspace, &repo, mr, cx);
                }
                invalidate::publish(cx, &scope, [On::Mrs(repo)].into());
            });
            result.map(|mr| Reply::MrCreated(Box::new(mr)))
        },
    )
}

pub(super) fn edit(
    repo: String,
    edit: ForgeEdit,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let core = crate::core(cx).clone();
    let (path, scope) = (repo.clone(), scope.clone());
    let merged = match &edit {
        ForgeEdit::Review {
            project,
            number,
            action: MrAction::Merge {
                auto_merge: false, ..
            },
        } => Some((project.clone(), *number)),
        _ => None,
    };
    let on = match &edit {
        ForgeEdit::Review { .. } => On::Mrs(repo.clone()),
        _ => On::Pipelines(repo.clone()),
    };
    let done = blocking::run(cx, move || match edit {
        ForgeEdit::Review {
            project,
            number,
            action,
        } => api::mr_action_on(&core, &path, &project, number, &action),
        ForgeEdit::Run(input) => api::run_pipeline(&core, &path, &input).map(drop),
        ForgeEdit::Pipeline {
            project,
            id,
            action,
        } => api::pipeline_action(&core, &path, &project, id, action),
        ForgeEdit::Job {
            project,
            id,
            action,
        } => api::job_action(&core, &path, &project, id, action),
    });
    crate::spawn_or(
        cx,
        || Err(crate::app_closed()),
        async move |cx| {
            let result = done.await;
            cx.update(|cx| {
                if result.is_ok()
                    && let Some((project, number)) = merged
                {
                    crate::hooks::mr_merged(&scope.workspace, &repo, &project, number, cx);
                }
                invalidate::publish(cx, &scope, [on].into());
            });
            result.map(|()| Reply::Written)
        },
    )
}

pub(super) fn fetch(
    repo: String,
    project: Project,
    number: u64,
    scope: &ScopeId,
    cx: &mut App,
) -> Task<Result<Reply>> {
    let path = repo.clone();
    Activity::global(cx).update(cx, |activity, cx| {
        activity.run_op_in(
            scope.clone(),
            &repo,
            &format!("Fetch !{number}"),
            move |core, id, progress| {
                let remote = api::forge_hosts(core, &path)?
                    .mr_remote
                    .ok_or_else(|| Error::Other("No MR remote; choose one in Settings".into()))?;
                let mr = api::get_mr(core, &path, number)?;
                if mr.target_project != project {
                    return Err(Error::Other(
                        "The merge request project changed. Reopen the merge request.".into(),
                    ));
                }
                let head = forge::head_ref(&mr);
                api::fetch_mr(core, &path, &remote, &head, &mr.target_branch, id, progress)
                    .map(Reply::MrFetched)
            },
            cx,
        )
    })
}

#[cfg(test)]
mod tests {
    use detached_core::accounts;
    use detached_core::git::testutil::Sandbox;
    use detached_core::types::{AccountInput, Provider};

    use super::run_options;

    #[test]
    fn run_options_works_for_unpushed_detached_and_unborn_branches() {
        let sb = Sandbox::new();
        let account = AccountInput {
            id: None,
            provider: Provider::GitlabSelfHosted,
            label: "GitLab".into(),
            base_url: "https://gitlab.example".into(),
            username: "dev".into(),
            token: Some("tok".into()),
        };
        accounts::save(&sb.state, account).unwrap();

        let repo = sb.path("repo");
        std::fs::create_dir_all(&repo).unwrap();
        sb.git(&repo, &["init", "-q"]);
        sb.git(
            &repo,
            &[
                "remote",
                "add",
                "origin",
                "https://gitlab.example/group/app.git",
            ],
        );
        let path = repo.display().to_string();

        let unborn = run_options(&sb.state, &path, None).unwrap().unwrap();
        assert_eq!(unborn.project.path, "group/app");

        sb.commit(&repo, "README.md", "hi\n", "Init");
        sb.git(&repo, &["switch", "-qc", "local-only"]);
        let unpushed = run_options(&sb.state, &path, None).unwrap().unwrap();
        assert_eq!(unpushed.project.path, "group/app");

        sb.git(&repo, &["checkout", "-q", "--detach"]);
        let detached = run_options(&sb.state, &path, None).unwrap().unwrap();
        assert_eq!(detached.project.path, "group/app");
    }
}
