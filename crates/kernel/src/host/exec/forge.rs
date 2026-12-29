use detached_core::council::tree;
use detached_core::forge;
use detached_core::state::AppState;
use detached_core::types::{
    Issue, MergeRequest, MrState, Pipeline, PipelineStatus, Project, Provider, Thread,
};
use serde_json::{Value, json};

use super::{Args, Ctx, Need, Out, RepoSnap, boolean, int, text, val};

const JOB_LOG_LINES: usize = 200;
const PAGE_BYTES: usize = 32 * 1024;
const DIFF_MAX_BYTES: usize = 128 * 1024;

impl<'a> Ctx<'a> {
    pub(super) fn mrs(&self, r: &'a RepoSnap, state: Option<&str>) -> Result<Out<'a>, String> {
        let open = state == Some("OPENED");
        let Some((_, listed)) = r.mrs.iter().find(|(o, _)| *o == open) else {
            let need = Need::Mrs(r.info.path.clone(), open);
            self.needs.borrow_mut().push(need);
            return Err(format!(
                "{}'s merge requests did not load in time",
                r.info.name
            ));
        };
        let listed = listed
            .as_ref()
            .map_err(|e| format!("{}'s merge requests: {e}", r.info.name))?;
        let of = |m: &&MergeRequest| state.is_none_or(|s| mr_state(&m.state) == s);
        Ok(Out::Rows(
            listed
                .iter()
                .filter(of)
                .map(|m| mr_row(&r.info.path, m, false))
                .collect(),
        ))
    }

    fn core(&self) -> Result<&AppState, String> {
        if !self.snap.asks {
            self.needs.borrow_mut().push(Need::Server);
            return Err("The forge is not asked yet.".into());
        }
        self.snap
            .core
            .as_deref()
            .ok_or_else(|| "Forge is unavailable.".into())
    }

    fn full_mr(&self, repo: &str, number: u64) -> Result<MergeRequest, String> {
        let key = (repo.to_string(), number);
        if let Some(cached) = self.full_mrs.borrow().get(&key) {
            return Ok(cached.clone());
        }
        let mr = forge::get_mr(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        self.full_mrs.borrow_mut().insert(key, mr.clone());
        Ok(mr)
    }

    pub(super) fn mr_row_full(&self, row: &Value) -> Result<Value, String> {
        if row["_full"] == true || self.snap.core.is_none() {
            return Ok(row.clone());
        }
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let mr = self.full_mr(repo, number)?;
        Ok(mr_row(repo, &mr, true))
    }

    pub(super) fn mr_field(&self, row: &Value, field: &str) -> Result<Out<'a>, String> {
        Ok(Out::Value(self.mr_row_full(row)?[field].clone()))
    }

    pub(super) fn repo_mr(&self, r: &'a RepoSnap, args: &Args<'_>) -> Result<Out<'a>, String> {
        let number = positive_u64(args, "number", "Merge request number")?;
        if self
            .snap
            .subject_mr
            .is_some_and(|allowed| allowed != Some(number))
        {
            return Ok(Out::Value(Value::Null));
        }
        let mr = self.full_mr(&r.info.path, number)?;
        Ok(Out::Row(mr_row(&r.info.path, &mr, true)))
    }

    pub(super) fn repo_issue(&self, r: &'a RepoSnap, args: &Args<'_>) -> Result<Out<'a>, String> {
        let number = positive_u64(args, "number", "Issue number")?;
        if self.snap.subject_mr.is_some() {
            return Ok(Out::Value(Value::Null));
        }
        let issue = forge::get_issue(self.core()?, std::path::Path::new(&r.info.path), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Row(issue_row(&issue)))
    }

    pub(super) fn repo_pipelines(
        &self,
        r: &'a RepoSnap,
        args: &Args<'_>,
    ) -> Result<Out<'a>, String> {
        if self.snap.subject_mr.is_some() {
            return Ok(Out::Rows(vec![]));
        }
        let all = boolean(args, "all") == Some(true);
        let list =
            forge::list_pipelines(self.core()?, std::path::Path::new(&r.info.path), all, None)
                .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            list.iter().map(|p| pipeline_row(&r.info.path, p)).collect(),
        ))
    }

    pub(super) fn mr_threads(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let threads = forge::mr_threads(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(threads.iter().map(thread_row).collect()))
    }

    pub(super) fn mr_pipelines(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let list = forge::mr_pipelines(self.core()?, std::path::Path::new(repo), number)
            .map_err(|e| e.to_string())?;
        Ok(Out::Rows(
            list.iter().map(|p| pipeline_row(repo, p)).collect(),
        ))
    }

    pub(super) fn mr_diff(&self, row: &Value, args: &Args<'_>) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let number = row["_number"].as_u64().unwrap_or_default();
        let offset = usize::try_from(int(args, "offset").unwrap_or(0))
            .map_err(|_| "The diff offset must be nonnegative.")?;
        let limit =
            int(args, "limit").map_or(PAGE_BYTES, |l| l.clamp(1, DIFF_MAX_BYTES as i64) as usize);
        let path = text(args, "path");
        let mr = self.full_mr(repo, number)?;
        let base = match mr.provider {
            Provider::Gitlab | Provider::GitlabSelfHosted => mr.base_sha.clone(),
            _ => detached_core::api::merge_base(self.core()?, repo, &mr.base_sha, &mr.head_sha)
                .unwrap_or_else(|_| mr.base_sha.clone()),
        };
        let full = tree::diff(
            self.env()?,
            std::path::Path::new(repo),
            &base,
            &mr.head_sha,
            path.as_slice(),
        )
        .map_err(|e| e.to_string())?;
        let (chunk, next_offset, complete) = slice_utf8(&full, offset, limit);
        Ok(Out::Row(json!({
            "path": path,
            "text": chunk,
            "nextOffset": next_offset,
            "complete": complete,
            "repo": repo,
            "base": base,
            "head": mr.head_sha,
        })))
    }

    pub(super) fn pipeline_jobs(&self, row: &Value) -> Result<Out<'a>, String> {
        let repo = row["_repo"].as_str().unwrap_or_default();
        let id = row["_id"].as_u64().unwrap_or_default();
        let project: Project =
            serde_json::from_value(row["_project"].clone()).map_err(|e| e.to_string())?;
        let stages = forge::pipeline_jobs(self.core()?, std::path::Path::new(repo), &project, id)
            .map_err(|e| e.to_string())?;
        let mut rows = Vec::new();
        for stage in stages {
            for job in stage.jobs {
                rows.push(json!({
                    "id": job.id.to_string(),
                    "name": job.name,
                    "stage": stage.name,
                    "status": pipeline_status(&job.status),
                    "duration": job.duration,
                    "_repo": repo,
                    "_project": row["_project"],
                    "_id": job.id,
                }));
            }
        }
        Ok(Out::Rows(rows))
    }

    pub(super) fn job_log(&self, row: &Value, args: &Args<'_>) -> Result<Out<'a>, String> {
        let tail = int(args, "tail");
        let page = int(args, "page");
        if tail.is_some() && page.is_some() {
            return Err("Pass either tail or page, not both.".into());
        }
        if tail.is_some_and(|n| n <= 0) {
            return Err("tail must be positive.".into());
        }
        if page.is_some_and(|p| p <= 0) {
            return Err("page must be at least 1.".into());
        }
        if tail.is_none() && page.is_none() && row["status"].as_str() != Some("FAILED") {
            return Ok(Out::Value(Value::Null));
        }
        let repo = row["_repo"].as_str().unwrap_or_default();
        let id = row["_id"].as_u64().unwrap_or_default();
        let project: Project =
            serde_json::from_value(row["_project"].clone()).map_err(|e| e.to_string())?;
        let chunk = forge::job_log(self.core()?, std::path::Path::new(repo), &project, id, 0)
            .map_err(|e| e.to_string())?;
        let clean = forge::strip_ansi(&chunk.text);
        val(slice_job_log(&clean, tail, page, PAGE_BYTES))
    }
}

fn mr_state(s: &MrState) -> &'static str {
    match s {
        MrState::Open => "OPENED",
        MrState::Merged => "MERGED",
        MrState::Closed => "CLOSED",
    }
}

fn pipeline_status(s: &PipelineStatus) -> &'static str {
    match s {
        PipelineStatus::Pending => "PENDING",
        PipelineStatus::Running => "RUNNING",
        PipelineStatus::Success => "SUCCESS",
        PipelineStatus::Failed => "FAILED",
        PipelineStatus::Cancelled => "CANCELLED",
        PipelineStatus::Skipped => "SKIPPED",
        PipelineStatus::Manual => "MANUAL",
    }
}

fn mr_row(repo: &str, m: &MergeRequest, full: bool) -> Value {
    json!({
        "id": m.number.to_string(),
        "title": m.title,
        "description": m.description,
        "state": mr_state(&m.state),
        "draft": m.draft,
        "author": m.author,
        "sourceBranch": m.source_branch,
        "targetBranch": m.target_branch,
        "mergeable": m.state == MrState::Open && m.blocking.is_none() && !m.has_conflicts,
        "conflicts": m.has_conflicts,
        "blocking": m.blocking,
        "approvals": {
            "by": m.approved_by,
            "required": m.approvals_required,
        },
        "labels": m.labels,
        "url": m.web_url,
        "_repo": repo,
        "_number": m.number,
        "_full": full,
    })
}

fn thread_row(t: &Thread) -> Value {
    let notes: Vec<Value> = t
        .notes
        .iter()
        .map(|n| {
            json!({
                "id": n.id,
                "author": n.author,
                "body": n.body,
                "created": n.time.to_string(),
            })
        })
        .collect();
    json!({
        "id": t.id,
        "resolved": t.resolved,
        "resolvable": t.resolvable,
        "path": t.position.as_ref().map(|p| p.path.as_str()),
        "line": t.position.as_ref().map(|p| p.line).filter(|line| *line > 0),
        "outdated": t.position.as_ref().is_some_and(|p| p.outdated),
        "notes": notes,
    })
}

fn issue_row(i: &Issue) -> Value {
    let comments: Vec<Value> = i
        .notes
        .iter()
        .map(|n| {
            json!({
                "id": n.id,
                "author": n.author,
                "body": n.body,
                "created": n.time.to_string(),
            })
        })
        .collect();
    json!({
        "number": i.number,
        "title": i.title,
        "body": i.description,
        "state": i.state,
        "author": i.author,
        "labels": i.labels,
        "url": i.web_url,
        "comments": comments,
    })
}

fn pipeline_row(repo: &str, p: &Pipeline) -> Value {
    json!({
        "id": p.id.to_string(),
        "status": pipeline_status(&p.status),
        "ref": p.ref_,
        "sha": p.sha,
        "url": p.web_url,
        "created": p.created.to_string(),
        "_repo": repo,
        "_id": p.id,
        "_project": p.project,
    })
}

fn positive_u64(args: &Args<'_>, name: &str, label: &str) -> Result<u64, String> {
    let n = int(args, name).unwrap_or_default();
    if n <= 0 {
        return Err(format!("{label} must be positive."));
    }
    Ok(n as u64)
}

fn slice_utf8(s: &str, offset: usize, limit: usize) -> (&str, Option<usize>, bool) {
    if offset >= s.len() {
        return ("", None, true);
    }
    let mut start = offset;
    while start > 0 && !s.is_char_boundary(start) {
        start -= 1;
    }
    let mut end = (start + limit).min(s.len());
    while end > start && !s.is_char_boundary(end) {
        end -= 1;
    }
    if end == start {
        end = start + s[start..].chars().next().map_or(0, char::len_utf8);
    }
    let complete = end >= s.len();
    (&s[start..end], (!complete).then_some(end), complete)
}

fn cap_head(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let mut end = limit;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

fn cap_tail(s: &str, limit: usize) -> String {
    if s.len() <= limit {
        return s.to_string();
    }
    let mut start = s.len() - limit;
    while start < s.len() && !s.is_char_boundary(start) {
        start += 1;
    }
    s[start..].to_string()
}

fn fit_lines<'a>(lines: impl IntoIterator<Item = &'a str>, budget: usize) -> usize {
    let (mut used, mut kept) = (0usize, 0usize);
    for (i, line) in lines.into_iter().enumerate() {
        let add = line.len() + usize::from(i > 0);
        if used + add > budget {
            break;
        }
        used += add;
        kept += 1;
    }
    kept
}

fn slice_job_log(clean: &str, tail: Option<i64>, page: Option<i64>, limit: usize) -> String {
    let lines: Vec<&str> = clean.lines().collect();
    if let Some(p) = page {
        let p = p as usize;
        let start = (p - 1).saturating_mul(JOB_LOG_LINES);
        let end = start.saturating_add(JOB_LOG_LINES).min(lines.len());
        let slice = &lines[start.min(lines.len())..end];
        let joined = slice.join("\n");
        if joined.len() <= limit {
            return joined;
        }
        let shown = cap_head(&joined, limit);
        let kept = fit_lines(slice.iter().copied(), shown.len());
        let omitted = slice.len() - kept;
        let noun = if omitted == 1 { "line" } else { "lines" };
        let from_end = lines.len().saturating_sub(start + kept).min(5000);
        return if end < lines.len() {
            format!(
                "{shown}\n[{omitted} {noun} of page {p} omitted (32 KB limit; next page: {} skips them; use tail: {from_end} for the end)]",
                p + 1
            )
        } else {
            format!(
                "{shown}\n[{omitted} {noun} of page {p} omitted (32 KB limit); use tail: {from_end} for the end of the log]"
            )
        };
    }
    let want = tail.map_or(JOB_LOG_LINES, |n| n.min(5000) as usize);
    let from = lines.len().saturating_sub(want);
    let slice = &lines[from..];
    let joined = slice.join("\n");
    if joined.len() <= limit {
        return joined;
    }
    let shown = cap_tail(&joined, limit);
    let kept = fit_lines(slice.iter().rev().copied(), shown.len());
    let omitted = slice.len() - kept;
    let noun = if omitted == 1 { "line" } else { "lines" };
    let first_page = from / JOB_LOG_LINES + 1;
    format!(
        "{shown}\n[{omitted} earlier {noun} of this tail omitted (32 KB limit); read from page: {first_page} or ask for a smaller tail]"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cut_job_log_pages_and_tails_report_omitted_lines() {
        let log: String = (0..220)
            .map(|n| format!("line-{n:03}-{}\n", "x".repeat(1015)))
            .collect();
        let p1 = slice_job_log(&log, None, Some(1), PAGE_BYTES);
        let p1_last = p1.lines().last().unwrap();
        assert!(p1_last.contains("169 lines of page 1 omitted"), "{p1_last}");
        assert!(p1_last.contains("page: 2"), "{p1_last}");
        assert!(p1_last.contains("tail: 189"), "{p1_last}");

        let p2 = slice_job_log(&log, None, Some(2), PAGE_BYTES);
        assert!(!p2.contains("omitted"), "{p2}");

        let t = slice_job_log(&log, Some(100), None, PAGE_BYTES);
        let t_last = t.lines().last().unwrap();
        assert!(
            t_last.contains("69 earlier lines of this tail omitted"),
            "{t_last}"
        );
        assert!(t_last.contains("page: 1"), "{t_last}");
    }
}
