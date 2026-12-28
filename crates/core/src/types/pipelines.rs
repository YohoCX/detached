//! Pipelines of a server, their jobs and what one does with them.

use serde::{Deserialize, Serialize};

use super::{PipelineStatus, Project};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Pipeline {
    pub id: u64,
    /// GitHub Actions workflow that owns this run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_id: Option<u64>,
    /// Job and pipeline actions address this project.
    pub project: Project,
    pub status: PipelineStatus,
    #[serde(rename = "ref")]
    pub ref_: String,
    pub sha: String,
    /// `push`, `merge_request_event`, `workflow_dispatch`, …
    pub source: String,
    pub created: i64,
    pub started: Option<i64>,
    pub finished: Option<i64>,
    pub web_url: String,
    pub cancellable: bool,
    pub retryable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Stage {
    /// On GitHub the workflow's name.
    pub name: String,
    pub status: PipelineStatus,
    pub jobs: Vec<Job>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub name: String,
    pub status: PipelineStatus,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: u64,
    pub name: String,
    pub status: PipelineStatus,
    /// Seconds.
    pub duration: Option<u64>,
    pub allow_failure: bool,
    pub cancellable: bool,
    pub playable: bool,
    pub retryable: bool,
    /// The log can be followed while the job runs (GitLab).
    pub live_log: bool,
    /// It stands for the pipeline it started, at `web_url`, and has no log.
    #[serde(default)]
    pub downstream: bool,
    pub web_url: String,
    /// GitHub's steps; empty on GitLab.
    pub steps: Vec<Step>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum PipelineAction {
    Retry,
    /// GitHub: re-run the failed jobs.
    RetryFailed,
    Cancel,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub enum JobAction {
    Retry,
    Cancel,
    Play,
}

/// A GitHub workflow that `run_pipeline` can dispatch.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Workflow {
    pub id: String,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RunPipeline {
    pub project: Project,
    pub branch: String,
    /// GitHub: the workflow to dispatch.
    pub workflow: Option<String>,
    /// GitLab variables, or GitHub workflow inputs.
    pub variables: Vec<(String, String)>,
}

/// Log bytes from `offset`; the next call starts at `next`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct JobLogChunk {
    pub text: String,
    pub next: u64,
    /// The job has finished and the log is whole.
    pub complete: bool,
    /// The host can return another page immediately.
    #[serde(default)]
    pub more: bool,
}
