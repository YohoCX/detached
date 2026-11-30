use std::collections::HashSet;

use detached_core::api;
use detached_core::error::Result;
use detached_core::state::AppState;
use detached_core::types::{
    CommitSummary, FileChange, Hunk, JobLogChunk, MergeRequest, MrFilter, Pipeline, Project,
    Provider, Side, Stage, Thread,
};
use gpui::{App, Task};
use serde::{Deserialize, Serialize};

use super::{Call, Reply, Scope, invalid};
use crate::doc::DiffDoc;
use crate::forge::{Listed, setup_problem};

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeRead {
    Mrs(MrFilter),
    CurrentMr,
    Mr(u64),
    Pipelines { mr: Option<u64>, all: bool },
    PipelineHosts,
    Jobs { project: Project, pipeline: u64 },
    Log { project: Project, job: u64, offset: u64 },
    Comparison { mr: Box<MergeRequest>, head: String },
    Hunks(DiffDoc),
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ForgeView {
    Mrs(Listed),
    CurrentMr(Option<MergeRequest>),
    Mr(MrDetail),
    Pipelines(Vec<Pipeline>),
    PipelineHosts(PipelineHosts),
    Jobs(Vec<Stage>),
    Log(JobLogChunk),
    Comparison(MrComparison, Option<MergeRequest>),
    Hunks(Vec<Hunk>),
}

#[derive(Clone, Serialize, Deserialize)]
pub struct MrDetail {
    pub mr: MergeRequest,
    pub threads: Vec<Thread>,
}

#[derive(Serialize, Deserialize)]
pub struct PipelineHosts {
    pub github: HashSet<String>,
    pub setup: Option<String>,
}

#[derive(Serialize, Deserialize)]
pub struct MrComparison {
    pub base: String,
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
        self.forge_read(cx, repo, ForgeRead::Jobs { project, pipeline }, |view| match view {
            ForgeView::Jobs(stages) => Some(stages),
            _ => None,
        })
    }

    pub fn job_log(
        &self,
        cx: &App,
        repo: String,
        project: Project,
        job: u64,
        offset: u64,
    ) -> Task<Result<JobLogChunk>> {
        self.forge_read(cx, repo, ForgeRead::Log { project, job, offset }, |view| match view {
            ForgeView::Log(chunk) => Some(chunk),
            _ => None,
        })
    }
}

pub(super) fn read(core: &AppState, repo: &str, read: ForgeRead) -> Result<Reply> {
    let view = match read {
        ForgeRead::Mrs(filter) => ForgeView::Mrs(match setup_problem(&api::forge_hosts(core, repo)?) {
            Some(problem) => Listed::Setup(problem),
            None => Listed::Mrs(api::list_mrs(core, repo, filter)?),
        }),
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
        ForgeRead::Jobs { project, pipeline } => {
            ForgeView::Jobs(api::pipeline_jobs(core, repo, &project, pipeline)?)
        }
        ForgeRead::Log { project, job, offset } => {
            ForgeView::Log(api::job_log_page(core, repo, &project, job, offset)?)
        }
        ForgeRead::Comparison { mr, head } => comparison(core, repo, &mr, head)?,
        ForgeRead::Hunks(doc) => {
            let (Side::Rev { rev: base }, Side::Rev { rev: head }) = (doc.left, doc.right) else {
                return Err(invalid());
            };
            ForgeView::Hunks(api::hunk_ranges(
                core, repo, &base, &head, &doc.path, doc.orig_path.as_deref(),
            )?)
        }
    };
    Ok(Reply::Forge(Box::new(view)))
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
    Ok(ForgeView::Comparison(MrComparison { base, head, moved, commits, files }, reloaded))
}
