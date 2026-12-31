use std::time::Duration;

use serde_json::{Value, json};

use super::http::{Api, optional};
use super::log::{chunk, chunk_reply, chunk_tail};
use super::*;
use crate::logger;
use crate::os::now;
use crate::said::Hold;

pub struct GitHub(pub Api);

const THREADS: &str = "query($owner:String!,$name:String!,$number:Int!,$after:String){\
repository(owner:$owner,name:$name){pullRequest(number:$number){\
reviewThreads(first:100,after:$after){pageInfo{hasNextPage endCursor}\
nodes{id isResolved isOutdated path line originalLine diffSide \
comments(first:100){pageInfo{hasNextPage}nodes{databaseId body createdAt author{login}}}}}}}}";

const PR_FIELDS: &str = "number title state isDraft headRefName baseRefName \
updatedAt url author{login} headRepository{nameWithOwner} assignees(first:100){nodes{login}} \
reviewRequests(first:100){nodes{requestedReviewer{...on User{login}}}} \
latestOpinionatedReviews(first:100){nodes{state author{login}}} \
commits(last:1){nodes{commit{statusCheckRollup{state}}}}";

fn repo(p: &Project) -> String {
    format!("/repos/{}", p.path)
}

fn status(v: &Value) -> PipelineStatus {
    use PipelineStatus::*;
    match (v["status"].as_str(), v["conclusion"].as_str()) {
        (Some("completed"), Some("success" | "neutral")) => Success,
        (Some("completed"), Some("cancelled")) => Cancelled,
        (Some("completed"), Some("skipped" | "stale")) => Skipped,
        (Some("completed"), Some("action_required")) => Manual,
        (Some("completed"), _) => Failed,
        (Some("in_progress"), _) => Running,
        _ => Pending,
    }
}

pub(super) fn pipeline(p: &Project, v: &Value) -> Pipeline {
    let done = v["status"] == "completed";
    Pipeline {
        id: v["id"].as_u64().unwrap_or_default(),
        workflow_id: v["workflow_id"].as_u64(),
        project: p.clone(),
        status: status(v),
        ref_: s(&v["head_branch"]),
        sha: s(&v["head_sha"]),
        source: s(&v["event"]),
        created: time(&v["created_at"]),
        started: opt_time(&v["run_started_at"]),
        finished: done.then(|| opt_time(&v["updated_at"])).flatten(),
        web_url: s(&v["html_url"]),
        cancellable: !done,
        retryable: done,
    }
}

/// A general comment or a review's body: a thread of one note.
fn one(v: &Value, time_key: &str) -> Thread {
    Thread {
        id: s(&v["node_id"]),
        resolvable: false,
        resolved: false,
        replyable: false,
        reply_to: String::new(),
        position: None,
        notes: vec![Note {
            id: s(&v["node_id"]),
            author: s(&v["user"]["login"]),
            body: s(&v["body"]),
            time: time(&v[time_key]),
        }],
        more: false,
    }
}

fn mutation(name: &str, input: &str) -> String {
    format!("mutation($id:ID!){{{name}(input:{{{input}:$id}}){{clientMutationId}}}}")
}

impl GitHub {
    fn runs(&self, p: &Project, q: &str) -> Result<Vec<Pipeline>> {
        let v = self.0.get(&format!("{}/actions/runs?{q}", repo(p)))?;
        Ok(arr(&v["workflow_runs"]).map(|r| pipeline(p, r)).collect())
    }

    fn reviews(&self, p: &Project, n: u64) -> Result<Vec<Value>> {
        let path = format!("{}/pulls/{n}/reviews?per_page=100", repo(p));
        self.0.list(&path, None, usize::MAX)
    }

    fn submit_review(
        &self,
        pr: &str,
        (base_sha, head_sha): (&str, &str),
        body: &str,
        comments: &[ReviewComment],
        verdict: ReviewVerdict,
    ) -> Result<()> {
        let trimmed = body.trim();
        if head_sha.is_empty()
            || (verdict == ReviewVerdict::RequestChanges && trimmed.is_empty())
            || (verdict == ReviewVerdict::Comment && trimmed.is_empty() && comments.is_empty())
        {
            return Err(Error::Other(
                "A review needs its revision and words or comments".into(),
            ));
        }
        if !comments.is_empty() {
            if base_sha.is_empty() {
                return Err(Error::Other(
                    "A review needs its revision, summary, and comments".into(),
                ));
            }
            let current = self.0.get(pr)?;
            if current["base"]["sha"].as_str() != Some(base_sha) {
                return Err(Error::Other(
                    "The pull request revision changed. Review the new diff before submitting"
                        .into(),
                ));
            }
        }
        let (event, expected) = match verdict {
            ReviewVerdict::Comment => ("COMMENT", "COMMENTED"),
            ReviewVerdict::Approve => ("APPROVE", "APPROVED"),
            ReviewVerdict::RequestChanges => ("REQUEST_CHANGES", "CHANGES_REQUESTED"),
        };
        let mut payload = json!({"commit_id": head_sha, "event": event});
        if !trimmed.is_empty() {
            payload["body"] = json!(body);
        }
        if !comments.is_empty() {
            let items: Vec<_> = comments
                .iter()
                .map(|c| {
                    let side = match c.side {
                        DiffSide::Old => "LEFT",
                        DiffSide::New => "RIGHT",
                    };
                    json!({"body": c.body, "path": c.path, "line": c.line, "side": side})
                })
                .collect();
            payload["comments"] = json!(items);
        }
        let sent = self
            .0
            .send("POST", &format!("{pr}/reviews"), Some(payload))?;
        if sent["commit_id"].as_str() != Some(head_sha)
            || sent["id"].as_u64().is_none()
            || sent["state"] != expected
        {
            return Err(Error::Other(
                "GitHub returned an unexpected review response".into(),
            ));
        }
        Ok(())
    }

    /// The PR with its reviews, runs and source repo; `base` is the target repo's JSON.
    fn full(&self, p: &Project, n: u64, base: &Value) -> Result<MergeRequest> {
        use MergeMethod::*;
        let v = self.0.get(&format!("{}/pulls/{n}", repo(p)))?;
        let head_sha = s(&v["head"]["sha"]);
        let runs = optional(self.runs(p, &format!("head_sha={head_sha}&per_page=100")))?
            .unwrap_or_default();
        // Each reviewer's latest approving or blocking review.
        let mut last: Vec<(String, String)> = vec![];
        for r in optional(self.reviews(p, n))?.unwrap_or_default() {
            let (user, st) = (s(&r["user"]["login"]), s(&r["state"]));
            if matches!(st.as_str(), "APPROVED" | "CHANGES_REQUESTED" | "DISMISSED") {
                last.retain(|(u, _)| !u.eq_ignore_ascii_case(&user));
                last.push((user, st));
            }
        }
        let approved_by: Vec<String> = last
            .iter()
            .filter(|(_, st)| st == "APPROVED")
            .map(|(u, _)| u.clone())
            .collect();
        let mut reviewers: Vec<String> = arr(&v["requested_reviewers"])
            .map(|r| s(&r["login"]))
            .collect();
        for (u, _) in &last {
            if !reviewers.iter().any(|r| r.eq_ignore_ascii_case(u)) {
                reviewers.push(u.clone());
            }
        }
        let mut src_name = s(&v["head"]["repo"]["full_name"]);
        let src = match src_name.as_str() {
            "" => Value::Null,
            n if n.eq_ignore_ascii_case(&p.path) => base.clone(),
            n => match optional(self.0.get(&format!("/repos/{n}")))? {
                Some(v) => v,
                None => {
                    src_name.clear();
                    Value::Null
                }
            },
        };
        let state = match (
            v["state"].as_str(),
            v["merged"] == true || !v["merged_at"].is_null(),
        ) {
            (_, true) => MrState::Merged,
            (Some("open"), _) => MrState::Open,
            _ => MrState::Closed,
        };
        let blocking = match (&state, v["mergeable_state"].as_str()) {
            (MrState::Open, Some("clean" | "unstable" | "has_hooks")) => None,
            (MrState::Open, Some("dirty")) => Some("conflicts"),
            (MrState::Open, Some("blocked")) => Some("blocked by branch protection"),
            (MrState::Open, Some("behind")) => Some("the head branch is behind the base"),
            (MrState::Open, Some("draft")) => Some("draft"),
            (MrState::Open, _) => Some("checking mergeability"),
            _ => Some("not open"),
        };
        let allowed = |k: &str| base[k] != false;
        Ok(MergeRequest {
            provider: self.0.account.provider.clone(),
            number: n,
            title: s(&v["title"]),
            description: s(&v["body"]),
            state,
            draft: v["draft"] == true,
            author: s(&v["user"]["login"]),
            // Empty when GitHub no longer names it: the fork was deleted.
            source_project: Project {
                host: p.host.clone(),
                path: src_name,
            },
            source_branch: s(&v["head"]["ref"]),
            target_project: p.clone(),
            target_branch: s(&v["base"]["ref"]),
            base_sha: s(&v["base"]["sha"]),
            start_sha: String::new(),
            head_sha,
            labels: arr(&v["labels"]).map(|l| s(&l["name"])).collect(),
            reviewers,
            approved: approved_by
                .iter()
                .any(|u| u.eq_ignore_ascii_case(&self.0.account.username)),
            approved_by,
            approvals_required: None,
            has_conflicts: v["mergeable_state"].as_str() == Some("dirty"),
            blocking: blocking.map(Hold::from),
            merge_methods: [
                (allowed("allow_merge_commit"), Merge),
                (allowed("allow_squash_merge"), Squash),
                (allowed("allow_rebase_merge"), Rebase),
            ]
            .into_iter()
            .filter_map(|(ok, m)| ok.then_some(m))
            .collect(),
            squash: false,
            delete_source_branch: false,
            can_delete_source_branch: src["permissions"]["push"] == true
                && src["default_branch"] != v["head"]["ref"],
            auto_merge: !v["auto_merge"].is_null(),
            pipeline: {
                let runs = last_runs(&runs);
                (!runs.is_empty()).then(|| rollup(runs.into_iter().map(|r| r.status.clone())))
            },
            web_url: s(&v["html_url"]),
            project_url: s(&v["base"]["repo"]["html_url"]),
            updated: time(&v["updated_at"]),
        })
    }

    /// Deletes the merged branch in its source project, only with push access there and while
    /// it still points at the merged head.
    fn delete_branch(&self, head: &Value, sha: &str) -> Result<()> {
        let src = s(&head["repo"]["full_name"]);
        if src.is_empty() || self.0.get(&format!("/repos/{src}"))?["permissions"]["push"] != true {
            return Ok(());
        }
        let branch = enc(&s(&head["ref"])).replace("%2F", "/");
        let at = self.0.get(&format!("/repos/{src}/git/ref/heads/{branch}"));
        if at.is_ok_and(|r| r["object"]["sha"] == sha) {
            self.0.send(
                "DELETE",
                &format!("/repos/{src}/git/refs/heads/{branch}"),
                None,
            )?;
        }
        Ok(())
    }
}

impl Forge for GitHub {
    /// One GraphQL request per filter, using search for user-scoped open lists.
    fn mrs(&self, p: &Project, filter: MrFilter) -> Result<Vec<MergeRequest>> {
        let me = self.0.account.username.as_str();
        let qualifier = match filter {
            MrFilter::Mine => Some("author"),
            MrFilter::ReviewRequested => Some("user-review-requested"),
            MrFilter::Assigned => Some("assignee"),
            _ => None,
        };
        let d = if let Some(qualifier) = qualifier {
            let q = format!("repo:{} is:pr is:open {qualifier}:{me}", p.path);
            let query = format!(
                "query($q:String!){{search(query:$q,type:ISSUE,first:{LIST})\
                 {{nodes{{...on PullRequest{{{PR_FIELDS}}}}}}}}}"
            );
            self.0.graphql(&query, json!({"q": q}))?
        } else {
            let (owner, name) = p.path.split_once('/').unwrap_or_default();
            let states = match filter {
                MrFilter::All => json!(["OPEN", "CLOSED", "MERGED"]),
                _ => json!(["OPEN"]),
            };
            let query = format!(
                "query($owner:String!,$name:String!,$states:[PullRequestState!]){{\
                 repository(owner:$owner,name:$name){{pullRequests(states:$states,first:{LIST},\
                 orderBy:{{field:UPDATED_AT,direction:DESC}}){{nodes{{{PR_FIELDS}}}}}}}}}"
            );
            let vars = json!({"owner": owner, "name": name, "states": states});
            self.0.graphql(&query, vars)?
        };
        let nodes = match qualifier {
            Some(_) => &d["search"]["nodes"],
            None => &d["repository"]["pullRequests"]["nodes"],
        };
        Ok(arr(nodes)
            .filter(|v| v["number"].is_u64())
            .map(|v| {
                let approved_by: Vec<String> = arr(&v["latestOpinionatedReviews"]["nodes"])
                    .filter(|r| r["state"] == "APPROVED")
                    .map(|r| s(&r["author"]["login"]))
                    .collect();
                let rollup = &v["commits"]["nodes"][0]["commit"]["statusCheckRollup"]["state"];
                let source = v["headRepository"]["nameWithOwner"].as_str();
                MergeRequest {
                    provider: self.0.account.provider.clone(),
                    number: v["number"].as_u64().unwrap_or_default(),
                    title: s(&v["title"]),
                    description: String::new(),
                    state: match v["state"].as_str() {
                        Some("OPEN") => MrState::Open,
                        Some("MERGED") => MrState::Merged,
                        _ => MrState::Closed,
                    },
                    draft: v["isDraft"] == true,
                    author: s(&v["author"]["login"]),
                    source_project: Project {
                        host: p.host.clone(),
                        path: source.unwrap_or(&p.path).into(),
                    },
                    source_branch: s(&v["headRefName"]),
                    target_project: p.clone(),
                    target_branch: s(&v["baseRefName"]),
                    base_sha: String::new(),
                    start_sha: String::new(),
                    head_sha: String::new(),
                    labels: vec![],
                    reviewers: vec![],
                    approved: approved_by.iter().any(|u| u.eq_ignore_ascii_case(me)),
                    approved_by,
                    approvals_required: None,
                    has_conflicts: false,
                    blocking: None,
                    merge_methods: vec![],
                    squash: false,
                    delete_source_branch: false,
                    can_delete_source_branch: false,
                    auto_merge: false,
                    pipeline: rollup.as_str().map(|r| match r {
                        "SUCCESS" => PipelineStatus::Success,
                        "FAILURE" | "ERROR" => PipelineStatus::Failed,
                        _ => PipelineStatus::Pending,
                    }),
                    web_url: s(&v["url"]),
                    project_url: String::new(),
                    updated: time(&v["updatedAt"]),
                }
            })
            .collect())
    }

    fn find_mr(&self, p: &Project, source: &Project, branch: &str) -> Result<Option<MergeRequest>> {
        let owner = source.path.split('/').next().unwrap_or_default();
        let head = enc(&format!("{owner}:{branch}"));
        let path = format!("{}/pulls?state=open&head={head}&per_page=100", repo(p));
        let list = self.0.list(&path, None, 100)?;
        let found = list.iter().find(|v| {
            v["head"]["ref"] == branch
                && v["head"]["repo"]["full_name"]
                    .as_str()
                    .is_some_and(|n| n.eq_ignore_ascii_case(&source.path))
        });
        match found.and_then(|v| v["number"].as_u64()) {
            Some(n) => Ok(Some(self.mr(p, n)?)),
            None => Ok(None),
        }
    }

    fn mr(&self, p: &Project, n: u64) -> Result<MergeRequest> {
        self.full(p, n, &self.0.get(&repo(p))?)
    }

    fn issue(&self, p: &Project, n: u64) -> Result<Issue> {
        let v = self.0.get(&format!("{}/issues/{n}", repo(p)))?;
        let comments = format!("{}/issues/{n}/comments?per_page=100", repo(p));
        let notes = (self.0.list(&comments, None, usize::MAX)?.iter())
            .map(|c| Note {
                id: c["id"].to_string(),
                author: s(&c["user"]["login"]),
                body: s(&c["body"]),
                time: time(&c["created_at"]),
            })
            .collect();
        Ok(Issue {
            number: n,
            title: s(&v["title"]),
            description: s(&v["body"]),
            state: s(&v["state"]).to_ascii_lowercase(),
            labels: arr(&v["labels"]).map(|l| s(&l["name"])).collect(),
            author: s(&v["user"]["login"]),
            web_url: s(&v["html_url"]),
            notes,
        })
    }

    fn comment_issue(&self, p: &Project, n: u64, body: &str) -> Result<()> {
        self.0
            .send(
                "POST",
                &format!("{}/issues/{n}/comments", repo(p)),
                Some(json!({"body": body})),
            )
            .map(drop)
    }

    fn threads(&self, p: &Project, n: u64) -> Result<Vec<Thread>> {
        let (owner, name) = p.path.split_once('/').unwrap_or_default();
        let mut out = vec![];
        let mut after = Value::Null;
        loop {
            let vars = json!({"owner": owner, "name": name, "number": n, "after": after});
            let d = self.0.graphql(THREADS, vars)?;
            let t = &d["repository"]["pullRequest"]["reviewThreads"];
            for x in arr(&t["nodes"]) {
                let notes: Vec<Note> = arr(&x["comments"]["nodes"])
                    .map(|c| Note {
                        id: c["databaseId"].to_string(),
                        author: s(&c["author"]["login"]),
                        body: s(&c["body"]),
                        time: time(&c["createdAt"]),
                    })
                    .collect();
                let line = x["line"].as_u64().or(x["originalLine"].as_u64());
                let path = s(&x["path"]);
                out.push(Thread {
                    id: s(&x["id"]),
                    resolvable: true,
                    resolved: x["isResolved"] == true,
                    replyable: true,
                    reply_to: notes.first().map(|n| n.id.clone()).unwrap_or_default(),
                    position: (!path.is_empty()).then(|| Position {
                        path,
                        side: if x["diffSide"] == "LEFT" {
                            DiffSide::Old
                        } else {
                            DiffSide::New
                        },
                        line: line.unwrap_or_default() as u32,
                        outdated: x["isOutdated"] == true,
                    }),
                    notes,
                    more: x["comments"]["pageInfo"]["hasNextPage"] == true,
                });
            }
            if t["pageInfo"]["hasNextPage"] != true {
                break;
            }
            after = t["pageInfo"]["endCursor"].clone();
        }
        let comments = format!("{}/issues/{n}/comments?per_page=100", repo(p));
        out.extend(
            self.0
                .list(&comments, None, usize::MAX)?
                .iter()
                .map(|c| one(c, "created_at")),
        );
        let reviews = self.reviews(p, n)?;
        out.extend(
            reviews
                .iter()
                .filter(|r| r["state"] != "PENDING" && !s(&r["body"]).is_empty())
                .map(|r| one(r, "submitted_at")),
        );
        out.sort_by_key(|t| t.notes.first().map(|n| n.time));
        Ok(out)
    }

    fn act(&self, p: &Project, n: u64, a: &MrAction) -> Result<()> {
        let pr = format!("{}/pulls/{n}", repo(p));
        let post = |path: String, body: Value| self.0.send("POST", &path, Some(body)).map(drop);
        let node = || -> Result<Value> { Ok(self.0.get(&pr)?["node_id"].clone()) };
        let patch = |state: &str| {
            let body = json!({"state": state});
            self.0.send("PATCH", &pr, Some(body)).map(drop)
        };
        match a {
            MrAction::Comment { body } => post(
                format!("{}/issues/{n}/comments", repo(p)),
                json!({"body": body}),
            ),
            MrAction::Reply { reply_to, body } => post(
                format!("{pr}/comments/{}/replies", enc(reply_to)),
                json!({"body": body}),
            ),
            MrAction::LineComment {
                body,
                path,
                old_line,
                new_line,
                head_sha,
                ..
            } => {
                let (line, side) = match new_line {
                    Some(l) => (Some(l), "RIGHT"),
                    None => (old_line.as_ref(), "LEFT"),
                };
                let b = json!({"body": body, "commit_id": head_sha, "path": path, "line": line, "side": side});
                post(format!("{pr}/comments"), b)
            }
            MrAction::ReviewComments {
                base_sha,
                head_sha,
                body,
                comments,
                verdict,
            } => self.submit_review(&pr, (base_sha, head_sha), body, comments, *verdict),
            MrAction::Resolve {
                thread_id,
                resolved,
            } => {
                let m = match resolved {
                    true => "resolveReviewThread",
                    false => "unresolveReviewThread",
                };
                self.0
                    .graphql(&mutation(m, "threadId"), json!({"id": thread_id}))
                    .map(drop)
            }
            MrAction::Approve { head_sha } => {
                if head_sha.is_empty() {
                    return Err(Error::Other(
                        "Refresh the pull request before approving".into(),
                    ));
                }
                post(
                    format!("{pr}/reviews"),
                    json!({"event": "APPROVE", "commit_id": head_sha}),
                )
            }
            MrAction::RequestChanges { body } => post(
                format!("{pr}/reviews"),
                json!({"event": "REQUEST_CHANGES", "body": body}),
            ),
            MrAction::Unapprove => Err(unsupported("Unapprove")),
            MrAction::Merge {
                method,
                delete_source_branch,
                auto_merge,
                head_sha,
            } => {
                let m = match method {
                    MergeMethod::Merge => "merge",
                    MergeMethod::Squash => "squash",
                    MergeMethod::Rebase => "rebase",
                };
                if *auto_merge {
                    if *delete_source_branch {
                        return Err(Error::Other(
                            "GitHub cannot delete the branch after an auto-merge".into(),
                        ));
                    }
                    let q = "mutation($id:ID!,$m:PullRequestMergeMethod!,$sha:GitObjectID){\
                        enablePullRequestAutoMerge(input:{pullRequestId:$id,mergeMethod:$m,\
                        expectedHeadOid:$sha}){clientMutationId}}";
                    let vars = json!({"id": node()?, "m": m.to_uppercase(), "sha": head_sha});
                    return self.0.graphql(q, vars).map(drop);
                }
                let head = self.0.get(&pr)?["head"].clone();
                let body = json!({"merge_method": m, "sha": head_sha});
                self.0.send("PUT", &format!("{pr}/merge"), Some(body))?;
                if *delete_source_branch && let Err(e) = self.delete_branch(&head, head_sha) {
                    logger::warn("forge", format!("The branch of #{n} was not deleted: {e}"));
                }
                Ok(())
            }
            MrAction::SetDraft { draft } => {
                let m = match draft {
                    true => "convertPullRequestToDraft",
                    false => "markPullRequestReadyForReview",
                };
                self.0
                    .graphql(&mutation(m, "pullRequestId"), json!({"id": node()?}))
                    .map(drop)
            }
            MrAction::Close => patch("closed"),
            MrAction::Reopen => patch("open"),
        }
    }

    fn default_branch(&self, p: &Project) -> Result<String> {
        Ok(s(&self.0.get(&repo(p))?["default_branch"]))
    }

    fn create(
        &self,
        p: &Project,
        source: &Project,
        branch: &str,
        input: &CreateMr,
    ) -> Result<MergeRequest> {
        let head = match source == p {
            true => branch.to_string(),
            false => format!(
                "{}:{branch}",
                source.path.split('/').next().unwrap_or_default()
            ),
        };
        let body = json!({
            "title": input.title, "body": input.description, "head": head,
            "base": input.target_branch, "draft": input.draft,
        });
        let v = self
            .0
            .send("POST", &format!("{}/pulls", repo(p)), Some(body))?;
        let number = v["number"].as_u64().unwrap_or_default();
        let made = |_| {
            let at = (number, &v["html_url"]);
            made(&self.0.account, (p, source), branch, input, at)
        };
        Ok(self.mr(p, number).unwrap_or_else(made))
    }

    fn pipelines(&self, p: &Project, branch: Option<&str>) -> Result<Vec<Pipeline>> {
        let q = match branch {
            Some(b) => format!("&branch={}", enc(b)),
            None => String::new(),
        };
        self.runs(p, &format!("per_page=20{q}"))
    }

    fn mr_pipelines(&self, p: &Project, n: u64) -> Result<Vec<Pipeline>> {
        let sha = s(&self.0.get(&format!("{}/pulls/{n}", repo(p)))?["head"]["sha"]);
        self.runs(p, &format!("head_sha={sha}&per_page=100"))
    }

    fn jobs(&self, p: &Project, id: u64) -> Result<Vec<Stage>> {
        let path = format!("{}/actions/runs/{id}/jobs?per_page=100", repo(p));
        let list = self.0.list(&path, Some("jobs"), usize::MAX)?;
        let Some(first) = list.first() else {
            return Ok(vec![]);
        };
        let jobs: Vec<Job> = list
            .iter()
            .map(|j| {
                let done = j["status"] == "completed";
                let took = opt_time(&j["completed_at"]).zip(opt_time(&j["started_at"]));
                Job {
                    id: j["id"].as_u64().unwrap_or_default(),
                    name: s(&j["name"]),
                    status: status(j),
                    duration: took.filter(|_| done).map(|(e, b)| (e - b).max(0) as u64),
                    allow_failure: false,
                    cancellable: false,
                    playable: false,
                    retryable: done,
                    live_log: false,
                    downstream: false,
                    web_url: s(&j["html_url"]),
                    steps: arr(&j["steps"])
                        .map(|st| Step {
                            name: s(&st["name"]),
                            status: status(st),
                        })
                        .collect(),
                }
            })
            .collect();
        Ok(vec![Stage {
            name: s(&first["workflow_name"]),
            status: rollup(jobs.iter().map(|j| j.status.clone())),
            jobs,
        }])
    }

    fn pipeline_action(&self, p: &Project, id: u64, a: PipelineAction) -> Result<()> {
        let verb = match a {
            PipelineAction::Retry => "rerun",
            PipelineAction::RetryFailed => "rerun-failed-jobs",
            PipelineAction::Cancel => "cancel",
        };
        let path = format!("{}/actions/runs/{id}/{verb}", repo(p));
        self.0.send("POST", &path, None).map(drop)
    }

    fn job_action(&self, p: &Project, id: u64, a: JobAction) -> Result<()> {
        match a {
            JobAction::Retry => {
                let path = format!("{}/actions/jobs/{id}/rerun", repo(p));
                self.0.send("POST", &path, None).map(drop)
            }
            JobAction::Cancel => Err(unsupported("Cancelling one job")),
            JobAction::Play => Err(unsupported("Playing a job")),
        }
    }

    /// GitHub serves a job's log only once it has finished.
    fn job_log(
        &self,
        p: &Project,
        id: u64,
        offset: Option<u64>,
        limit: usize,
    ) -> Result<JobLogChunk> {
        if let Some(offset) = offset {
            let job = self.0.get(&format!("{}/actions/jobs/{id}", repo(p)))?;
            if job["status"] != "completed" {
                return Ok(chunk(&[], offset, false, limit));
            }
        }
        let log = self.0.log_range(
            &format!("{}/actions/jobs/{id}/logs", repo(p)),
            offset,
            limit,
        )?;
        Ok(match offset {
            Some(offset) => chunk_reply(&log, offset, true, limit),
            None => chunk_tail(&log, true),
        })
    }

    fn workflows(&self, p: &Project) -> Result<Vec<Workflow>> {
        let path = format!("{}/actions/workflows?per_page=100", repo(p));
        let list = self.0.list(&path, Some("workflows"), usize::MAX)?;
        Ok(list
            .iter()
            .filter(|w| w["state"] == "active")
            .map(|w| Workflow {
                id: w["id"].to_string(),
                name: s(&w["name"]),
            })
            .collect())
    }

    /// Dispatches the workflow and waits up to 10 s for its run to appear.
    fn run(&self, input: &RunPipeline) -> Result<Option<Pipeline>> {
        let p = &input.project;
        let wf = input.workflow.as_deref();
        let wf = enc(wf.ok_or_else(|| Error::Other("No workflow chosen".into()))?);
        let runs = format!(
            "{}/actions/workflows/{wf}/runs?event=workflow_dispatch&branch={}&per_page=1",
            repo(p),
            enc(&input.branch)
        );
        let latest = || -> Result<Value> { Ok(self.0.get(&runs)?["workflow_runs"][0].clone()) };
        let before = latest()?["id"].as_u64().unwrap_or_default();
        let inputs: serde_json::Map<String, Value> = input
            .variables
            .iter()
            .map(|(k, v)| (k.clone(), json!(v)))
            .collect();
        let body = json!({"ref": input.branch, "inputs": inputs});
        let path = format!("{}/actions/workflows/{wf}/dispatches", repo(p));
        if let Err(e) = self.0.send("POST", &path, Some(body)) {
            return Err(
                match e.to_string().contains("'workflow_dispatch' trigger") {
                    true => Error::Other("This workflow cannot be started by hand".into()),
                    false => e,
                },
            );
        }
        let start = now();
        while now() - start < 10 {
            let Ok(r) = latest() else { break };
            if r["id"].as_u64().unwrap_or_default() > before {
                return Ok(Some(pipeline(p, &r)));
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        Ok(None)
    }
}
