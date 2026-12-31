use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use super::http::{Api, optional};
use super::log::{chunk_reply, chunk_tail};
use super::*;
use crate::logger;
use crate::said::Hold;

pub struct GitLab {
    api: Api,
    /// Project paths by id, for forks and MR pipelines.
    paths: Mutex<HashMap<u64, String>>,
}

const DIFF_SHAS: [&str; 3] = ["base_sha", "start_sha", "head_sha"];

const ACTIVE: [&str; 6] = [
    "created",
    "waiting_for_resource",
    "preparing",
    "pending",
    "running",
    "scheduled",
];

fn pr(p: &Project) -> String {
    format!("/projects/{}", enc(&p.path))
}

fn status(s: &str) -> PipelineStatus {
    use PipelineStatus::*;
    match s {
        "running" | "canceling" => Running,
        "success" => Success,
        "failed" => Failed,
        "canceled" => Cancelled,
        "skipped" => Skipped,
        "manual" => Manual,
        _ => Pending,
    }
}

fn mr_state(s: &str) -> MrState {
    match s {
        "opened" | "locked" => MrState::Open,
        "merged" => MrState::Merged,
        _ => MrState::Closed,
    }
}

pub fn strip_draft(t: &str) -> &str {
    let lower = t.to_ascii_lowercase();
    ["draft:", "[draft]", "(draft)", "wip:", "[wip]"]
        .iter()
        .find(|d| lower.starts_with(*d))
        .map_or(t, |d| t[d.len()..].trim_start())
}

pub(super) fn draft_title(t: &str, draft: bool) -> String {
    let bare = strip_draft(t);
    if draft {
        format!("Draft: {bare}")
    } else {
        bare.into()
    }
}

fn pipeline(p: &Project, v: &Value) -> Pipeline {
    let st = s(&v["status"]);
    let (created, started) = (time(&v["created_at"]), opt_time(&v["started_at"]));
    // A list has no times of the run itself.
    let ended = ["success", "failed", "canceled"].contains(&st.as_str());
    let whole = started.is_none() && ended;
    let whole = whole.then(|| opt_time(&v["updated_at"])).flatten();
    Pipeline {
        id: v["id"].as_u64().unwrap_or_default(),
        workflow_id: None,
        project: p.clone(),
        status: status(&st),
        ref_: s(&v["ref"]),
        sha: s(&v["sha"]),
        source: s(&v["source"]),
        created,
        started: started.or(whole.map(|_| created)),
        finished: opt_time(&v["finished_at"]).or(whole),
        web_url: s(&v["web_url"]),
        cancellable: ACTIVE.contains(&st.as_str()),
        retryable: matches!(st.as_str(), "failed" | "canceled"),
    }
}

impl GitLab {
    pub fn new(api: Api) -> GitLab {
        GitLab {
            api,
            paths: Mutex::default(),
        }
    }

    fn project_of(&self, p: &Project, id: &Value) -> Result<Project> {
        let id = id.as_u64().unwrap_or_default();
        let known = self.paths.lock().unwrap().get(&id).cloned();
        let path = match known {
            Some(path) => path,
            None => match optional(self.api.get(&format!("/projects/{id}")))? {
                Some(v) => {
                    let path = s(&v["path_with_namespace"]);
                    self.paths.lock().unwrap().insert(id, path.clone());
                    path
                }
                None => String::new(),
            },
        };
        Ok(Project {
            host: p.host.clone(),
            path,
        })
    }

    fn mr_json(&self, p: &Project, n: u64) -> Result<Value> {
        self.api.get(&format!("{}/merge_requests/{n}", pr(p)))
    }

    /// `project` is the target project's JSON.
    fn full(&self, p: &Project, v: &Value, project: &Value) -> Result<MergeRequest> {
        use MergeMethod::*;
        let n = v["iid"].as_u64().unwrap_or_default();
        let approvals = optional(
            self.api
                .get(&format!("{}/merge_requests/{n}/approvals", pr(p))),
        )?
        .unwrap_or(Value::Null);
        let source_project = match v["source_project_id"].as_u64() {
            Some(id) if Some(id) == v["target_project_id"].as_u64() => p.clone(),
            Some(_) => self.project_of(p, &v["source_project_id"])?,
            None => Project {
                host: p.host.clone(),
                path: String::new(),
            },
        };
        let can_delete_source_branch = !source_project.path.is_empty();
        let approved_by: Vec<String> = arr(&approvals["approved_by"])
            .map(|a| s(&a["user"]["username"]))
            .collect();
        let has_conflicts =
            v["has_conflicts"] == true || v["detailed_merge_status"].as_str() == Some("conflict");
        let approvals_required = approvals["approvals_required"].as_u64().map(|n| n as u32);
        let blocking = if v["state"].as_str() == Some("locked") {
            Some("being merged".into())
        } else {
            match v["detailed_merge_status"].as_str() {
                Some("mergeable") => None,
                Some(d) => Some(d.replace('_', " ")),
                None => (v["merge_status"] != "can_be_merged").then(|| "cannot be merged".into()),
            }
        };
        Ok(MergeRequest {
            provider: self.api.account.provider.clone(),
            number: n,
            title: s(&v["title"]),
            description: s(&v["description"]),
            state: mr_state(v["state"].as_str().unwrap_or_default()),
            draft: v["draft"] == true || v["work_in_progress"] == true,
            author: s(&v["author"]["username"]),
            source_project,
            source_branch: s(&v["source_branch"]),
            target_project: p.clone(),
            target_branch: s(&v["target_branch"]),
            base_sha: s(&v["diff_refs"]["base_sha"]),
            start_sha: s(&v["diff_refs"]["start_sha"]),
            head_sha: s(&v["diff_refs"]["head_sha"]),
            labels: arr(&v["labels"]).map(s).collect(),
            reviewers: arr(&v["reviewers"]).map(|r| s(&r["username"])).collect(),
            approved: approvals["user_has_approved"] == true
                || approved_by.contains(&self.api.account.username),
            approved_by,
            approvals_required,
            has_conflicts,
            blocking: blocking.map(Hold::from),
            merge_methods: {
                let plain = match project["merge_method"].as_str() {
                    Some("ff") => Rebase,
                    _ => Merge,
                };
                match project["squash_option"].as_str() {
                    Some("always") => vec![Squash],
                    Some("never") => vec![plain],
                    Some("default_on") => vec![Squash, plain],
                    _ => vec![plain, Squash],
                }
            },
            squash: v["squash"] == true,
            delete_source_branch: v["force_remove_source_branch"] == true,
            can_delete_source_branch,
            auto_merge: v["merge_when_pipeline_succeeds"] == true,
            pipeline: v["head_pipeline"]["status"].as_str().map(status),
            web_url: s(&v["web_url"]),
            project_url: s(&project["web_url"]),
            updated: time(&v["updated_at"]),
        })
    }

    /// The list in one GraphQL request, with only what the list shows.
    fn listed(&self, p: &Project, filter: &MrFilter) -> Result<Vec<MergeRequest>> {
        let me = json!(self.api.account.username);
        let args = match filter {
            MrFilter::Open => ",state:opened".into(),
            MrFilter::Mine => format!(",state:opened,authorUsername:{me}"),
            MrFilter::ReviewRequested => format!(",state:opened,reviewerUsername:{me}"),
            MrFilter::Assigned => format!(",state:opened,assigneeUsername:{me}"),
            MrFilter::All => String::new(),
        };
        let q = format!(
            "query($path:ID!){{project(fullPath:$path){{mergeRequests(sort:UPDATED_DESC,first:{LIST}{args})\
             {{nodes{{iid title state draft sourceBranch targetBranch updatedAt webUrl author{{username}} \
             approvedBy{{nodes{{username}}}} headPipeline{{status}} sourceProject{{fullPath}}}}}}}}}}"
        );
        let d = self.api.graphql(&q, json!({"path": p.path}))?;
        let nodes = d["project"]["mergeRequests"]["nodes"].as_array();
        let nodes = nodes.ok_or_else(|| Error::Other(format!("No project {}", p.path)))?;
        Ok(nodes
            .iter()
            .map(|v| {
                let approved_by: Vec<String> = arr(&v["approvedBy"]["nodes"])
                    .map(|u| s(&u["username"]))
                    .collect();
                let source = v["sourceProject"]["fullPath"].as_str();
                MergeRequest {
                    provider: self.api.account.provider.clone(),
                    number: s(&v["iid"]).parse().unwrap_or_default(),
                    title: s(&v["title"]),
                    description: String::new(),
                    state: mr_state(&s(&v["state"])),
                    draft: v["draft"] == true,
                    author: s(&v["author"]["username"]),
                    source_project: Project {
                        host: p.host.clone(),
                        path: source.unwrap_or(&p.path).into(),
                    },
                    source_branch: s(&v["sourceBranch"]),
                    target_project: p.clone(),
                    target_branch: s(&v["targetBranch"]),
                    base_sha: String::new(),
                    start_sha: String::new(),
                    head_sha: String::new(),
                    labels: vec![],
                    reviewers: vec![],
                    approved: approved_by.contains(&self.api.account.username),
                    approved_by,
                    approvals_required: None,
                    has_conflicts: false,
                    blocking: None,
                    merge_methods: vec![],
                    squash: false,
                    delete_source_branch: false,
                    can_delete_source_branch: false,
                    auto_merge: false,
                    pipeline: v["headPipeline"]["status"]
                        .as_str()
                        .map(|x| status(&x.to_ascii_lowercase())),
                    web_url: s(&v["webUrl"]),
                    project_url: String::new(),
                    updated: time(&v["updatedAt"]),
                }
            })
            .collect())
    }

    /// Two requests per MR, for instances whose GraphQL lacks a field.
    fn mrs_rest(&self, p: &Project, filter: MrFilter) -> Result<Vec<MergeRequest>> {
        let q = match filter {
            MrFilter::Open => "state=opened".into(),
            MrFilter::Mine => "state=opened&scope=created_by_me".into(),
            MrFilter::ReviewRequested => format!(
                "state=opened&reviewer_username={}",
                enc(&self.api.account.username)
            ),
            MrFilter::Assigned => "state=opened&scope=assigned_to_me".into(),
            MrFilter::All => "state=all".to_string(),
        };
        let path = format!(
            "{}/merge_requests?{q}&order_by=updated_at&per_page={LIST}",
            pr(p)
        );
        let list = self.api.list(&path, None, LIST)?;
        let project = self.api.get(&pr(p))?;
        each(&list, |m| {
            let v = self.mr_json(p, m["iid"].as_u64().unwrap_or_default())?;
            self.full(p, &v, &project)
        })
    }

    /// `auto_merge` from GitLab 17.11, `merge_when_pipeline_succeeds` before.
    fn auto_merge_key(&self) -> Result<&'static str> {
        let v = s(&self.api.get("/version")?["version"]);
        let n: Vec<u32> = v
            .split(['.', '-'])
            .take(2)
            .filter_map(|x| x.parse().ok())
            .collect();
        Ok(match n >= vec![17, 11] {
            true => "auto_merge",
            false => "merge_when_pipeline_succeeds",
        })
    }
}

impl Forge for GitLab {
    fn mrs(&self, p: &Project, filter: MrFilter) -> Result<Vec<MergeRequest>> {
        self.listed(p, &filter)
            .or_else(|_| self.mrs_rest(p, filter))
    }

    fn find_mr(&self, p: &Project, source: &Project, branch: &str) -> Result<Option<MergeRequest>> {
        let id = self.api.get(&pr(source))?["id"].clone();
        let path = format!(
            "{}/merge_requests?state=opened&source_branch={}&per_page=100",
            pr(p),
            enc(branch)
        );
        let list = self.api.list(&path, None, 100)?;
        match list.iter().find(|m| m["source_project_id"] == id) {
            Some(m) => Ok(Some(self.mr(p, m["iid"].as_u64().unwrap_or_default())?)),
            None => Ok(None),
        }
    }

    fn mr(&self, p: &Project, n: u64) -> Result<MergeRequest> {
        self.full(p, &self.mr_json(p, n)?, &self.api.get(&pr(p))?)
    }

    fn issue(&self, p: &Project, n: u64) -> Result<Issue> {
        let v = self.api.get(&format!("{}/issues/{n}", pr(p)))?;
        let path = format!("{}/issues/{n}/notes?sort=asc&per_page=100", pr(p));
        let notes = (self.api.list(&path, None, usize::MAX)?.iter())
            .filter(|n| n["system"] != true)
            .map(|n| Note {
                id: n["id"].to_string(),
                author: s(&n["author"]["username"]),
                body: s(&n["body"]),
                time: time(&n["created_at"]),
            })
            .collect();
        let state = match s(&v["state"]).to_ascii_lowercase().as_str() {
            "opened" | "open" => "open".into(),
            other => other.into(),
        };
        Ok(Issue {
            number: n,
            title: s(&v["title"]),
            description: s(&v["description"]),
            state,
            labels: arr(&v["labels"]).map(s).collect(),
            author: s(&v["author"]["username"]),
            web_url: s(&v["web_url"]),
            notes,
        })
    }

    fn comment_issue(&self, p: &Project, n: u64, body: &str) -> Result<()> {
        self.api
            .send(
                "POST",
                &format!("{}/issues/{n}/notes", pr(p)),
                Some(json!({"body": body})),
            )
            .map(drop)
    }

    fn threads(&self, p: &Project, n: u64) -> Result<Vec<Thread>> {
        let mr = self.mr_json(p, n)?;
        let refs = &mr["diff_refs"];
        let path = format!("{}/merge_requests/{n}/discussions?per_page=100", pr(p));
        let ds = self.api.list(&path, None, usize::MAX)?;
        Ok(ds
            .iter()
            .filter_map(|d| {
                let notes: Vec<&Value> = arr(&d["notes"]).filter(|n| n["system"] != true).collect();
                let pos = &notes.first()?["position"];
                let new = pos["new_line"].as_u64();
                let (key, side) = match new {
                    Some(_) => ("new_path", DiffSide::New),
                    None => ("old_path", DiffSide::Old),
                };
                let position = pos.is_object().then(|| Position {
                    path: s(&pos[key]),
                    side,
                    line: new.or(pos["old_line"].as_u64()).unwrap_or_default() as u32,
                    outdated: DIFF_SHAS.into_iter().any(|key| pos[key] != refs[key]),
                });
                let resolvable: Vec<_> = notes.iter().filter(|n| n["resolvable"] == true).collect();
                Some(Thread {
                    id: s(&d["id"]),
                    resolved: !resolvable.is_empty()
                        && resolvable.iter().all(|n| n["resolved"] == true),
                    resolvable: !resolvable.is_empty(),
                    replyable: true,
                    reply_to: s(&d["id"]),
                    position,
                    notes: notes
                        .iter()
                        .map(|n| Note {
                            id: n["id"].to_string(),
                            author: s(&n["author"]["username"]),
                            body: s(&n["body"]),
                            time: time(&n["created_at"]),
                        })
                        .collect(),
                    more: false,
                })
            })
            .collect())
    }

    fn act(&self, p: &Project, n: u64, a: &MrAction) -> Result<()> {
        let mr = format!("{}/merge_requests/{n}", pr(p));
        let (method, path, body) = match a {
            MrAction::Comment { body } => ("POST", format!("{mr}/notes"), json!({"body": body})),
            MrAction::Reply { reply_to, body } => (
                "POST",
                format!("{mr}/discussions/{}/notes", enc(reply_to)),
                json!({"body": body}),
            ),
            MrAction::LineComment {
                body,
                path,
                old_path,
                old_line,
                new_line,
                base_sha,
                start_sha,
                head_sha,
            } => {
                let current = self.mr_json(p, n)?;
                let refs = &current["diff_refs"];
                let revision = [base_sha, start_sha, head_sha];
                if DIFF_SHAS
                    .into_iter()
                    .zip(revision)
                    .any(|(key, sha)| sha.is_empty() || refs[key].as_str() != Some(sha))
                {
                    return Err(Error::Other(
                        "The diff revision changed or is unavailable. Refresh before commenting"
                            .into(),
                    ));
                }
                let mut pos = json!({
                    "position_type": "text", "base_sha": refs["base_sha"],
                    "start_sha": refs["start_sha"], "head_sha": refs["head_sha"],
                    "old_path": old_path, "new_path": path,
                });
                if let Some(l) = old_line {
                    pos["old_line"] = json!(l);
                }
                if let Some(l) = new_line {
                    pos["new_line"] = json!(l);
                }
                let reply = self.api.send(
                    "POST",
                    &format!("{mr}/discussions"),
                    Some(json!({"body": body, "position": pos})),
                )?;
                let returned = &reply["notes"][0]["position"];
                if DIFF_SHAS
                    .into_iter()
                    .chain(["old_path", "new_path", "old_line", "new_line"])
                    .any(|key| returned[key] != pos[key])
                {
                    return Err(Error::Other(format!(
                        "GitLab created a discussion with an unexpected position (discussion {}). Refresh and check the discussion before trying again",
                        s(&reply["id"]),
                    )));
                }
                return Ok(());
            }
            MrAction::ReviewComments { .. } => return Err(unsupported("Batched review comments")),
            MrAction::Resolve {
                thread_id,
                resolved,
            } => (
                "PUT",
                format!("{mr}/discussions/{}", enc(thread_id)),
                json!({"resolved": resolved}),
            ),
            MrAction::Approve { head_sha } => {
                if head_sha.is_empty() {
                    return Err(Error::Other(
                        "Refresh the merge request before approving".into(),
                    ));
                }
                ("POST", format!("{mr}/approve"), json!({"sha": head_sha}))
            }
            MrAction::Unapprove => ("POST", format!("{mr}/unapprove"), json!({})),
            MrAction::RequestChanges { body } => {
                if !body.trim().is_empty() {
                    return Err(Error::Other(
                        "Post review comments separately on GitLab".into(),
                    ));
                }
                let query = "mutation($input: MergeRequestRequestChangesInput!) { \
                    mergeRequestRequestChanges(input: $input) { errors mergeRequest { iid } } }";
                let data = self.api.graphql(
                    query,
                    json!({
                        "input": {"projectPath": p.path, "iid": n.to_string()},
                    }),
                )?;
                let payload = &data["mergeRequestRequestChanges"];
                let Some(errors) = payload["errors"].as_array() else {
                    return Err(Error::Other(
                        "GitLab returned an incomplete review response".into(),
                    ));
                };
                if !errors.is_empty() {
                    return Err(Error::Other(
                        errors.iter().map(s).collect::<Vec<_>>().join(", "),
                    ));
                }
                if payload["mergeRequest"]["iid"].as_str() != Some(&n.to_string()) {
                    return Err(Error::Other(
                        "GitLab returned an unexpected merge request".into(),
                    ));
                }
                return Ok(());
            }
            MrAction::Merge {
                method,
                delete_source_branch,
                auto_merge,
                head_sha,
            } => {
                let mut b = json!({
                    "squash": *method == MergeMethod::Squash,
                    "should_remove_source_branch": delete_source_branch, "sha": head_sha,
                });
                if *auto_merge {
                    b[self.auto_merge_key()?] = json!(true);
                }
                ("PUT", format!("{mr}/merge"), b)
            }
            MrAction::SetDraft { draft } => {
                let title = draft_title(&s(&self.mr_json(p, n)?["title"]), *draft);
                ("PUT", mr, json!({"title": title}))
            }
            MrAction::Close => ("PUT", mr, json!({"state_event": "close"})),
            MrAction::Reopen => ("PUT", mr, json!({"state_event": "reopen"})),
        };
        self.api.send(method, &path, Some(body)).map(drop)
    }

    fn default_branch(&self, p: &Project) -> Result<String> {
        Ok(s(&self.api.get(&pr(p))?["default_branch"]))
    }

    fn create(
        &self,
        p: &Project,
        source: &Project,
        branch: &str,
        input: &CreateMr,
    ) -> Result<MergeRequest> {
        let mut b = json!({
            "source_branch": branch, "target_branch": input.target_branch,
            "title": draft_title(&input.title, input.draft), "description": input.description,
        });
        if source != p {
            b["target_project_id"] = self.api.get(&pr(p))?["id"].clone();
        }
        let v = self
            .api
            .send("POST", &format!("{}/merge_requests", pr(source)), Some(b))?;
        let number = v["iid"].as_u64().unwrap_or_default();
        let made = |_| {
            let at = (number, &v["web_url"]);
            made(&self.api.account, (p, source), branch, input, at)
        };
        Ok(self.mr(p, number).unwrap_or_else(made))
    }

    fn pipelines(&self, p: &Project, branch: Option<&str>) -> Result<Vec<Pipeline>> {
        let q = match branch {
            Some(b) => format!("&ref={}", enc(b)),
            None => String::new(),
        };
        let v = self
            .api
            .get(&format!("{}/pipelines?per_page=20{q}", pr(p)))?;
        Ok(arr(&v).map(|x| pipeline(p, x)).collect())
    }

    fn mr_pipelines(&self, p: &Project, n: u64) -> Result<Vec<Pipeline>> {
        let v = self
            .api
            .get(&format!("{}/merge_requests/{n}/pipelines", pr(p)))?;
        arr(&v)
            .map(|x| Ok(pipeline(&self.project_of(p, &x["project_id"])?, x)))
            .collect()
    }

    fn jobs(&self, p: &Project, id: u64) -> Result<Vec<Stage>> {
        let list = |of: &str| {
            let path = format!("{}/pipelines/{id}/{of}per_page=100", pr(p));
            self.api.list(&path, None, usize::MAX)
        };
        let tries = list("jobs?include_retried=true&")?;
        let bridges = list("bridges?").unwrap_or_else(|e| {
            logger::again("forge", format!("Which pipelines it started: {e}"));
            vec![]
        });
        let mut jobs: Vec<(&Value, bool)> = tries.iter().map(|j| (j, false)).collect();
        jobs.extend(bridges.iter().map(|j| (j, true)));
        // Jobs are created stage by stage, so the ids of their first tries give the stage order.
        jobs.sort_by_key(|(j, _)| j["id"].as_u64());
        let mut stages: Vec<Stage> = vec![];
        for (j, downstream) in jobs {
            let child = &j["downstream_pipeline"]["web_url"];
            let st = s(&j["status"]);
            let job = Job {
                id: j["id"].as_u64().unwrap_or_default(),
                name: s(&j["name"]),
                status: status(&st),
                duration: j["duration"].as_f64().map(|d| d as u64),
                allow_failure: j["allow_failure"] == true,
                cancellable: !downstream && ACTIVE.contains(&st.as_str()),
                playable: !downstream && st == "manual",
                retryable: !downstream && matches!(&*st, "failed" | "canceled" | "success"),
                live_log: !downstream,
                downstream,
                web_url: s(if child.is_string() {
                    child
                } else {
                    &j["web_url"]
                }),
                steps: vec![],
            };
            let name = s(&j["stage"]);
            match stages.iter_mut().find(|s| s.name == name) {
                Some(s) => match s.jobs.iter_mut().find(|j| j.name == job.name) {
                    Some(tried) => *tried = job,
                    None => s.jobs.push(job),
                },
                None => stages.push(Stage {
                    name,
                    status: PipelineStatus::Skipped,
                    jobs: vec![job],
                }),
            }
        }
        for st in &mut stages {
            st.status = rollup(st.jobs.iter().map(|j| {
                match j.allow_failure && j.status == PipelineStatus::Failed {
                    true => PipelineStatus::Success,
                    false => j.status.clone(),
                }
            }));
        }
        Ok(stages)
    }

    fn pipeline_action(&self, p: &Project, id: u64, a: PipelineAction) -> Result<()> {
        let verb = match a {
            PipelineAction::Retry | PipelineAction::RetryFailed => "retry",
            PipelineAction::Cancel => "cancel",
        };
        let path = format!("{}/pipelines/{id}/{verb}", pr(p));
        self.api.send("POST", &path, None).map(drop)
    }

    fn job_action(&self, p: &Project, id: u64, a: JobAction) -> Result<()> {
        let verb = match a {
            JobAction::Retry => "retry",
            JobAction::Cancel => "cancel",
            JobAction::Play => "play",
        };
        self.api
            .send("POST", &format!("{}/jobs/{id}/{verb}", pr(p)), None)
            .map(drop)
    }

    fn job_log(
        &self,
        p: &Project,
        id: u64,
        offset: Option<u64>,
        limit: usize,
    ) -> Result<JobLogChunk> {
        let complete = match offset {
            None => true,
            Some(_) => {
                let st = s(&self.api.get(&format!("{}/jobs/{id}", pr(p)))?["status"]);
                !ACTIVE.contains(&st.as_str()) && st != "canceling"
            }
        };
        let log = self
            .api
            .log_range(&format!("{}/jobs/{id}/trace", pr(p)), offset, limit)?;
        Ok(match offset {
            Some(offset) => chunk_reply(&log, offset, complete, limit),
            None => chunk_tail(&log, complete),
        })
    }

    fn workflows(&self, _p: &Project) -> Result<Vec<Workflow>> {
        Ok(vec![])
    }

    fn run(&self, input: &RunPipeline) -> Result<Option<Pipeline>> {
        let variables: Vec<Value> = input
            .variables
            .iter()
            .map(|(k, v)| json!({"key": k, "value": v}))
            .collect();
        let body = json!({"ref": input.branch, "variables": variables});
        let v = self.api.send(
            "POST",
            &format!("{}/pipeline", pr(&input.project)),
            Some(body),
        )?;
        Ok(Some(pipeline(&input.project, &v)))
    }
}
