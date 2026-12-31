mod github;
mod gitlab;
pub(crate) mod http;
pub(crate) mod log;
mod project;
mod runs;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde_json::Value;

use crate::capped::CapMap;
use crate::error::{Error, Result, unread};
use crate::git::runner::{self, Kind, out};
use crate::sessions::Workset;
use crate::state::{AppState, Cancel};
use crate::types::*;
pub use gitlab::strip_draft;
pub use http::is_backoff;
use project::Remote;
pub(crate) use project::pushes_to;
pub use runs::last_runs;

/// GitHub's job log redirect target: https, or a local fake in tests and e2e.
pub fn blob_allowed(url: &str) -> bool {
    url.starts_with("https://") || crate::accounts::test_http(url)
}

pub fn api_base(provider: &Provider, base_url: &str) -> String {
    let base = base_url.trim_end_matches('/');
    match provider {
        Provider::Github => "https://api.github.com".into(),
        Provider::GithubEnterprise => format!("{base}/api/v3"),
        Provider::Gitlab | Provider::GitlabSelfHosted => format!("{base}/api/v4"),
    }
}

/// `GET /user` with the token; the login (GitHub) or username (GitLab) on success.
pub fn verify(provider: &Provider, base_url: &str, token: &str) -> VerifyResult {
    let req = http::agent(false).get(format!("{}/user", api_base(provider, base_url)));
    let (req, field) = match provider {
        Provider::Github | Provider::GithubEnterprise => (
            req.header("Authorization", format!("Bearer {token}")),
            "login",
        ),
        Provider::Gitlab | Provider::GitlabSelfHosted => {
            (req.header("PRIVATE-TOKEN", token), "username")
        }
    };
    let failed = |status, error: String| VerifyResult::Failed {
        status,
        error: error.into(),
    };
    let mut resp = match req.call() {
        Ok(r) => r,
        Err(e) => return failed(None, unread(base_url, &e).to_string()),
    };
    let status = resp.status();
    if !status.is_success() {
        let reason = status.canonical_reason().unwrap_or("request failed");
        return failed(Some(status.as_u16()), reason.into());
    }
    match resp.body_mut().read_json::<Value>() {
        Ok(v) => match v[field].as_str() {
            Some(user) => VerifyResult::Ok { user: user.into() },
            None => failed(Some(status.as_u16()), format!("no {field} in the response")),
        },
        Err(e) => failed(Some(status.as_u16()), e.to_string()),
    }
}

pub trait Forge: Sync {
    fn mrs(&self, p: &Project, filter: MrFilter) -> Result<Vec<MergeRequest>>;
    /// The open MR from `branch` of `source`.
    fn find_mr(&self, p: &Project, source: &Project, branch: &str) -> Result<Option<MergeRequest>>;
    fn mr(&self, p: &Project, n: u64) -> Result<MergeRequest>;
    fn threads(&self, p: &Project, n: u64) -> Result<Vec<Thread>>;
    fn issue(&self, p: &Project, n: u64) -> Result<Issue>;
    fn comment_issue(&self, p: &Project, n: u64, body: &str) -> Result<()>;
    fn act(&self, p: &Project, n: u64, a: &MrAction) -> Result<()>;
    fn default_branch(&self, p: &Project) -> Result<String>;
    fn create(
        &self,
        p: &Project,
        source: &Project,
        branch: &str,
        input: &CreateMr,
    ) -> Result<MergeRequest>;
    /// One branch's pipelines, or every branch's.
    fn pipelines(&self, p: &Project, branch: Option<&str>) -> Result<Vec<Pipeline>>;
    fn mr_pipelines(&self, p: &Project, n: u64) -> Result<Vec<Pipeline>>;
    fn jobs(&self, p: &Project, id: u64) -> Result<Vec<Stage>>;
    fn pipeline_action(&self, p: &Project, id: u64, a: PipelineAction) -> Result<()>;
    fn job_action(&self, p: &Project, id: u64, a: JobAction) -> Result<()>;
    fn job_log(&self, p: &Project, id: u64, at: Option<u64>, limit: usize) -> Result<JobLogChunk>;
    fn workflows(&self, p: &Project) -> Result<Vec<Workflow>>;
    /// None when it was started and is not to be seen yet.
    fn run(&self, input: &RunPipeline) -> Result<Option<Pipeline>>;
}

/// MRs per list, the most recently updated.
pub const LIST: usize = 50;
const DONE_CAP: usize = 256;

/// Whether an API base answers, in unix seconds.
#[derive(Default)]
struct Heard {
    last: i64,
    /// Until when reads leave it alone, as it did not answer.
    silent: i64,
}

/// What the forges told us, kept for the session.
#[derive(Default)]
pub struct Cache {
    /// Merged and closed MRs by account, project and number.
    done: Mutex<CapMap<String, MergeRequest, DONE_CAP>>,
    /// By API base and account: until when (unix seconds) it rate-limits us.
    limited: Mutex<BTreeMap<(String, String), i64>>,
    heard: Mutex<BTreeMap<String, Heard>>,
    /// GitHub GETs by account and URL: the ETag and the reply it came with.
    etags: Mutex<http::Etags>,
    agents: http::Agents,
    ssh: Mutex<project::SshCache>,
}

fn open(state: &AppState, r: &Remote) -> Result<(Box<dyn Forge>, Project)> {
    let p = r.project()?;
    let a = r.account.clone().expect("project() checked it");
    let token = state.tokens.get(&a.id)?;
    let token = token.ok_or_else(|| Error::Other(format!("No token stored for {}", a.label)))?;
    let api = http::Api::new(a, token, Arc::clone(&state.forge));
    let f: Box<dyn Forge> = match api.github {
        true => Box::new(github::GitHub(api)),
        false => Box::new(gitlab::GitLab::new(api)),
    };
    Ok((f, p))
}

fn mr_forge(state: &AppState, repo: &Path) -> Result<(Box<dyn Forge>, Project)> {
    open(state, &project::mr(state, repo)?)
}

/// The forge of a remote naming `p`, else of a remote on its host.
pub(super) fn forge_for(state: &AppState, repo: &Path, p: &Project) -> Result<Box<dyn Forge>> {
    let rs = project::remotes(state, repo)?;
    let named =
        |same: &dyn Fn(&Project) -> bool| rs.iter().find(|r| r.project().is_ok_and(|q| same(&q)));
    let r = named(&|q| q == p)
        .or_else(|| named(&|q| q.host == p.host))
        .ok_or_else(|| Error::Other(format!("No remote of this repo is on {}", p.host)))?;
    Ok(open(state, r)?.0)
}

type Placed = Option<(Remote, project::Source)>;

/// The current branch's remote and branch, to read of it; None without an upstream.
fn source(state: &AppState, repo: &Path) -> Result<Placed> {
    on_remote(state, repo, project::source(&state.env(), repo)?)
}

/// Where the current branch is pushed; None without a remote of its own.
fn pushed(state: &AppState, repo: &Path) -> Result<Placed> {
    let env = state.env();
    let Some(head) = project::head(&env, repo)? else {
        return Ok(None);
    };
    on_remote(state, repo, pushes_to(&env, repo, &head)?)
}

fn on_remote(state: &AppState, repo: &Path, at: Option<project::Source>) -> Result<Placed> {
    let Some(s) = at else { return Ok(None) };
    let r = project::remotes(state, repo)?
        .into_iter()
        .find(|r| r.name == s.remote);
    Ok(r.map(|r| (r, s)))
}

type NewFrom = (Box<dyn Forge>, Project, Project, String);

/// The MR project's forge, the MR project, and the project and branch the current branch is pushed to.
fn new_from(state: &AppState, repo: &Path) -> Result<NewFrom> {
    let (f, p) = mr_forge(state, repo)?;
    let (r, s) = pushed(state, repo)?.ok_or_else(not_pushed)?;
    let src = r.project()?;
    if src.host != p.host {
        return Err(Error::Other(format!(
            "The branch is on {}, the MR project on {}",
            src.host, p.host
        )));
    }
    Ok((f, p, src, s.branch))
}

pub fn forge_hosts(state: &AppState, repo: &Path) -> Result<ForgeHosts> {
    project::hosts(state, repo)
}

pub fn commit_url(state: &AppState, repo: &Path, sha: &str) -> Result<Option<String>> {
    let Ok(r) = project::mr(state, repo) else {
        return Ok(None);
    };
    let (Ok(p), Some(a)) = (r.project(), &r.account) else {
        return Ok(None);
    };
    let base = a.base_url.trim_end_matches('/');
    Ok(Some(match a.provider {
        Provider::Github | Provider::GithubEnterprise => format!("{base}/{}/commit/{sha}", p.path),
        _ => format!("{base}/{}/-/commit/{sha}", p.path),
    }))
}

pub fn list_mrs(state: &AppState, repo: &Path, filter: MrFilter) -> Result<Vec<MergeRequest>> {
    let (f, p) = mr_forge(state, repo)?;
    f.mrs(&p, filter)
}

pub fn current_mr(state: &AppState, repo: &Path) -> Result<Option<MergeRequest>> {
    let (f, p) = mr_forge(state, repo)?;
    let Some((r, s)) = source(state, repo)? else {
        return Ok(None);
    };
    match r.project() {
        Ok(src) if src.host == p.host => f.find_mr(&p, &src, &s.branch),
        _ => Ok(None),
    }
}

fn done_key(r: &Remote, number: u64) -> Result<String> {
    let p = r.project()?;
    let a = r.account.as_ref().map_or("", |a| a.id.as_str());
    Ok(format!("{a} {} {} {number}", p.host, p.path))
}

pub fn get_mr(state: &AppState, repo: &Path, number: u64) -> Result<MergeRequest> {
    let r = project::mr(state, repo)?;
    let key = done_key(&r, number)?;
    if let Some(m) = state.forge.done.lock().unwrap().get(&key) {
        return Ok(m.clone());
    }
    let (f, p) = open(state, &r)?;
    let m = f.mr(&p, number)?;
    if m.state == MrState::Merged {
        state.forge.done.lock().unwrap().insert(key, m.clone());
    }
    Ok(m)
}

pub(crate) fn sessions_for_mr(
    state: &AppState,
    sets: &[Workset],
    number: u64,
    cancel: &Cancel,
) -> Vec<String> {
    let mut mrs = HashMap::new();
    let env = state.env();
    sets.iter()
        .take_while(|_| !cancel.load(Ordering::Relaxed))
        .filter(|set| set.visible() || set.archived.is_some())
        .filter(|set| {
            set.members.iter().any(|member| {
                if cancel.load(Ordering::Relaxed) {
                    return false;
                }
                let main = Path::new(&member.repo);
                let (checkout, source) = if member.state.usable() {
                    let path = Path::new(&member.path);
                    (path, project::source(&env, path))
                } else if let Some(branch) = &member.branch {
                    (
                        main,
                        project::source_ref(&env, main, &format!("refs/heads/{branch}")),
                    )
                } else {
                    return false;
                };
                let Ok(Some(source)) = source else {
                    return false;
                };
                let mr = mrs
                    .entry(main)
                    .or_insert_with(|| get_mr(state, main, number).ok());
                mr.as_ref().is_some_and(|mr| {
                    mr.source_branch == source.branch
                        && project::remotes(state, checkout).is_ok_and(|remotes| {
                            remotes.into_iter().any(|remote| {
                                remote.name == source.remote
                                    && remote.project().is_ok_and(|p| p == mr.source_project)
                            })
                        })
                })
            })
        })
        .map(|set| set.id.clone())
        .collect()
}

pub fn mr_threads(state: &AppState, repo: &Path, number: u64) -> Result<Vec<Thread>> {
    let (f, p) = mr_forge(state, repo)?;
    f.threads(&p, number)
}

pub fn get_issue(state: &AppState, repo: &Path, number: u64) -> Result<Issue> {
    let (f, p) = mr_forge(state, repo)?;
    f.issue(&p, number)
}

pub fn comment_issue(state: &AppState, repo: &Path, number: u64, body: &str) -> Result<()> {
    let (f, p) = mr_forge(state, repo)?;
    f.comment_issue(&p, number, body)
}

fn not_pushed() -> Error {
    Error::Other(
        "The current branch is not pushed yet. Push it before opening a merge request.".into(),
    )
}

/// What the forge has of the current branch, as last seen.
fn pushed_sha(state: &AppState, repo: &Path) -> Result<String> {
    let sha = pushed(state, repo)?.and_then(|(_, s)| s.sha);
    sha.ok_or_else(not_pushed)
}

/// Checks that the current branch is pushed to a forge remote without unpushed local commits.
pub fn check_pushed(state: &AppState, repo: &Path) -> Result<()> {
    let sha = pushed_sha(state, repo)?;
    let ancestor = runner::run(
        &state.env(),
        repo,
        &["merge-base", "--is-ancestor", "HEAD", &sha],
        Kind::Read,
        runner::Opts::default(),
    )?;
    if ancestor.code != 0 {
        return Err(Error::Other(
            "The current branch has unpushed commits. Push it before opening a merge request."
                .into(),
        ));
    }
    Ok(())
}

/// The project used for pipeline reads and actions on `repo`.
pub fn pipeline_project(state: &AppState, repo: &Path) -> Result<Project> {
    match source(state, repo)? {
        Some((r, _)) => r.project(),
        None => project::mr(state, repo)?.project(),
    }
}

pub(crate) const BLOCK: &str = "forge";

#[derive(Default, serde::Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct Settings {
    delete_source_branch: bool,
}

/// Whether the user's settings opt into deleting the source branch when an agent merges an MR.
pub fn delete_source_branch_on_merge(settings: &crate::settings::Settings) -> bool {
    settings
        .block::<Settings>(BLOCK)
        .is_some_and(|f| f.delete_source_branch)
}

/// Strips ANSI escapes, control characters, carriage-return overwrites and GitLab section markers.
pub fn strip_ansi(raw: &str) -> String {
    let mut lines = Vec::new();
    for line in raw.split_terminator('\n') {
        let mut cleaned = String::with_capacity(line.len());
        let mut rest = line;
        let mut had_section = false;
        while let Some(idx) = rest.find("section_") {
            cleaned.push_str(&rest[..idx]);
            rest = &rest[idx..];
            if let Some(len) = gitlab_section_len(rest) {
                had_section = true;
                rest = &rest[len..];
            } else {
                cleaned.push_str("section_");
                rest = &rest["section_".len()..];
            }
        }
        cleaned.push_str(rest);
        let line = cleaned.trim_end_matches('\r');
        let bytes = line.as_bytes();
        let mut out = String::with_capacity(line.len());
        let (mut at, mut i) = (0, 0);
        while i < bytes.len() {
            if (bytes[i] >= 0x20 && bytes[i] != 0x7f) || bytes[i] == b'\t' {
                i += 1;
                continue;
            }
            out.push_str(&line[at..i]);
            i += match bytes[i] {
                0x1b => crate::ansi::escape_len(&line[i..]),
                b'\r' => {
                    out.clear();
                    1
                }
                _ => 1,
            };
            at = i;
        }
        out.push_str(&line[at..]);
        if had_section && out.is_empty() {
            continue;
        }
        lines.push(out);
    }
    lines.join("\n")
}

fn gitlab_section_len(s: &str) -> Option<usize> {
    let r = s.strip_prefix("section_")?;
    let r = r
        .strip_prefix("start:")
        .or_else(|| r.strip_prefix("end:"))?;
    let ts = r.bytes().take_while(u8::is_ascii_digit).count();
    let r = r[ts..].strip_prefix(':').filter(|_| ts > 0)?;
    let name = r
        .bytes()
        .take_while(|b| b.is_ascii_alphanumeric() || b"_.-".contains(b))
        .count();
    let mut r = &r[name..];
    if let Some(opts) = r.strip_prefix('[') {
        let end = opts.find(']')?;
        r = &opts[end + 1..];
    }
    let r = r.strip_prefix('\r').filter(|_| name > 0)?;
    let r = r.strip_prefix("\x1b[0K").unwrap_or(r);
    Some(s.len() - r.len())
}

/// The ref holding MR `number`'s head on its forge.
pub fn head_ref(m: &MergeRequest) -> String {
    match m.provider {
        Provider::Github | Provider::GithubEnterprise => format!("refs/pull/{}/head", m.number),
        Provider::Gitlab | Provider::GitlabSelfHosted => {
            format!("refs/merge-requests/{}/head", m.number)
        }
    }
}

/// The name of the remote that holds the repo's MRs.
pub fn mr_remote(state: &AppState, repo: &Path) -> Result<String> {
    Ok(project::mr(state, repo)?.name)
}

/// The project of the remote that holds the repo's MRs.
pub fn mr_project(state: &AppState, repo: &Path) -> Result<Project> {
    project::mr(state, repo)?.project()
}

pub fn mr_action(state: &AppState, repo: &Path, number: u64, action: &MrAction) -> Result<()> {
    mr_action_on(state, repo, None, number, action)
}

pub(crate) fn mr_action_on(
    state: &AppState,
    repo: &Path,
    target: Option<&Project>,
    number: u64,
    action: &MrAction,
) -> Result<()> {
    let r = project::mr(state, repo)?;
    let (f, p) = open(state, &r)?;
    if target.is_some_and(|target| target != &p) {
        return Err(Error::Other(
            "The merge request project changed. Reopen the merge request.".into(),
        ));
    }
    let key = done_key(&r, number)?;
    let res = f.act(&p, number, action);
    state.forge.done.lock().unwrap().remove(&key);
    res
}

pub fn new_mr(state: &AppState, repo: &Path) -> Result<NewMr> {
    pushed_sha(state, repo)?;
    let (f, p, src, branch) = new_from(state, repo)?;
    let title = out(
        &state.env(),
        repo,
        &["log", "-1", "--format=%s"],
        Kind::Read,
    )?;
    let open = f.find_mr(&p, &src, &branch).ok().flatten();
    Ok(NewMr {
        open: open.map(|mr| mr.label()),
        target_branch: f.default_branch(&p)?,
        source_project: src,
        source_branch: branch,
        target_project: p,
        title: title.trim().into(),
    })
}

pub fn create_mr(state: &AppState, repo: &Path, input: &CreateMr) -> Result<MergeRequest> {
    create_from(state, repo, input, None)
}

pub(crate) fn create_mr_from(
    state: &AppState,
    repo: &Path,
    input: &CreateMr,
    source: &NewMr,
) -> Result<MergeRequest> {
    create_from(state, repo, input, Some(source))
}

fn create_from(
    state: &AppState,
    repo: &Path,
    input: &CreateMr,
    source: Option<&NewMr>,
) -> Result<MergeRequest> {
    let (f, p, src, branch) = new_from(state, repo)?;
    if let Some(s) = source {
        if (&s.target_project, &s.source_project, &s.source_branch) != (&p, &src, &branch) {
            return Err(Error::Other(
                "The merge request source or project changed. Reopen the form.".into(),
            ));
        }
        check_pushed(state, repo)?;
    }
    f.create(&p, &src, &branch, input)
}

/// The remote and branch that `branch` is pushed to for a request into `target`, and whether it should follow them.
pub(crate) fn push_source(
    state: &AppState,
    repo: &Path,
    branch: &str,
    target: &str,
) -> Result<(String, String, bool)> {
    let remote = project::mr(state, repo)?;
    let (_, project) = open(state, &remote)?;
    let [push, follows] = project::places(&state.env(), repo, &format!("refs/heads/{branch}"))?;
    let at = push.unwrap_or_else(|| (remote.name, branch.into()));
    let src = project::remotes(state, repo)?
        .into_iter()
        .find(|r| r.name == at.0)
        .ok_or_else(|| Error::Other("The push remote is not on a forge.".into()))?;
    let p = src.project()?;
    if p.host != project.host || (p == project && at.1 == target) {
        return Err(Error::Other(
            "Choose a source branch on the MR forge, distinct from its target.".into(),
        ));
    }
    // One that follows another remote does so on purpose.
    let track = follows.is_none_or(|f| f != at && f.0 == at.0);
    Ok((at.0, at.1, track))
}

pub fn default_branch(state: &AppState, repo: &Path) -> Option<String> {
    if let Ok((f, p)) = mr_forge(state, repo)
        && let Ok(branch) = f.default_branch(&p)
        && !branch.is_empty()
    {
        return Some(branch);
    }
    crate::git::compare::default_branch(&state.env(), repo).ok()
}

/// The source project's pipelines of the current branch, a named branch, or every branch.
/// Without an upstream on the current branch, returns empty.
pub fn list_pipelines(
    state: &AppState,
    repo: &Path,
    all: bool,
    branch: Option<&str>,
) -> Result<Vec<Pipeline>> {
    if let Some(branch) = branch {
        let at = project::source_ref(&state.env(), repo, &format!("refs/heads/{branch}"))?;
        if let Some((r, s)) = on_remote(state, repo, at)? {
            let (f, p) = open(state, &r)?;
            return f.pipelines(&p, Some(s.branch.as_str()));
        }
        let (f, p) = mr_forge(state, repo)?;
        return f.pipelines(&p, Some(branch));
    }
    match source(state, repo)? {
        Some((r, s)) => {
            let (f, p) = open(state, &r)?;
            f.pipelines(&p, (!all).then_some(s.branch.as_str()))
        }
        None if all => {
            let (f, p) = mr_forge(state, repo)?;
            f.pipelines(&p, None)
        }
        None => Ok(vec![]),
    }
}

pub fn mr_pipelines(state: &AppState, repo: &Path, number: u64) -> Result<Vec<Pipeline>> {
    let (f, p) = mr_forge(state, repo)?;
    f.mr_pipelines(&p, number)
}

pub fn pipeline_jobs(
    state: &AppState,
    repo: &Path,
    project: &Project,
    id: u64,
) -> Result<Vec<Stage>> {
    forge_for(state, repo, project)?.jobs(project, id)
}

pub fn pipeline_action(
    state: &AppState,
    repo: &Path,
    project: &Project,
    id: u64,
    action: PipelineAction,
) -> Result<()> {
    forge_for(state, repo, project)?.pipeline_action(project, id, action)
}

pub fn job_action(
    state: &AppState,
    repo: &Path,
    project: &Project,
    id: u64,
    action: JobAction,
) -> Result<()> {
    forge_for(state, repo, project)?.job_action(project, id, action)
}

pub fn job_log(
    state: &AppState,
    repo: &Path,
    project: &Project,
    id: u64,
    offset: u64,
) -> Result<JobLogChunk> {
    job_log_page(state, repo, project, id, offset, usize::MAX)
}

pub fn job_log_page(
    state: &AppState,
    repo: &Path,
    project: &Project,
    id: u64,
    offset: u64,
    limit: usize,
) -> Result<JobLogChunk> {
    forge_for(state, repo, project)?.job_log(project, id, Some(offset), limit)
}

pub fn workflows(state: &AppState, repo: &Path, project: &Project) -> Result<Vec<Workflow>> {
    forge_for(state, repo, project)?.workflows(project)
}

pub fn run_pipeline(
    state: &AppState,
    repo: &Path,
    input: &RunPipeline,
) -> Result<Option<Pipeline>> {
    forge_for(state, repo, &input.project)?.run(input)
}

/// The request `number` that was just made as `input` and could not be read back.
fn made(
    account: &Account,
    (p, source): (&Project, &Project),
    branch: &str,
    input: &CreateMr,
    (number, web_url): (u64, &Value),
) -> MergeRequest {
    MergeRequest {
        provider: account.provider.clone(),
        number,
        title: input.title.clone(),
        description: input.description.clone(),
        state: MrState::Open,
        draft: input.draft,
        author: account.username.clone(),
        source_project: source.clone(),
        source_branch: branch.into(),
        target_project: p.clone(),
        target_branch: input.target_branch.clone(),
        base_sha: String::new(),
        start_sha: String::new(),
        head_sha: String::new(),
        labels: vec![],
        reviewers: vec![],
        approved_by: vec![],
        approved: false,
        approvals_required: None,
        has_conflicts: false,
        blocking: Some("not read yet".to_owned().into()),
        merge_methods: vec![],
        squash: false,
        delete_source_branch: false,
        can_delete_source_branch: false,
        auto_merge: false,
        pipeline: None,
        web_url: s(web_url),
        project_url: String::new(),
        updated: crate::os::now(),
    }
}

/// The bare title, whether it is a draft's or not.
pub(crate) fn bare_title(title: &str) -> String {
    gitlab::draft_title(title, false)
}

fn s(v: &Value) -> String {
    v.as_str().unwrap_or_default().into()
}

fn arr(v: &Value) -> impl Iterator<Item = &Value> {
    v.as_array().into_iter().flatten()
}

fn unsupported(what: &str) -> Error {
    Error::Other(format!("{what} is not supported by this forge"))
}

/// Percent-encodes everything but unreserved characters.
pub(crate) fn enc(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Unix seconds of an ISO 8601 time such as `2024-01-15T10:20:30.123Z`, `…+05:00` or `…+0500`.
pub(crate) fn opt_time(v: &Value) -> Option<i64> {
    let t = v.as_str()?;
    let n = |a: usize, b: usize| t.get(a..b)?.parse::<i64>().ok();
    let (y, m, d) = (n(0, 4)?, n(5, 7)?, n(8, 10)?);
    let secs = n(11, 13)? * 3600 + n(14, 16)? * 60 + n(17, 19)?;
    let tz = t[19..].trim_start_matches(|c: char| c == '.' || c.is_ascii_digit());
    let off = match tz.as_bytes().first() {
        Some(c @ (b'+' | b'-')) => {
            let rest = &tz[1..];
            let hh = rest.get(0..2)?.parse::<i64>().ok()?;
            let mins = rest.get(2..).unwrap_or_default();
            let mins = mins.strip_prefix(':').unwrap_or(mins);
            if mins.len() != 2 {
                return None;
            }
            let mm = mins.parse::<i64>().ok()?;
            let o = hh * 3600 + mm * 60;
            if *c == b'-' { -o } else { o }
        }
        Some(b'Z' | b'z') if tz.len() == 1 => 0,
        None => 0,
        _ => return None,
    };
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let (era, yoe) = (y.div_euclid(400), y.rem_euclid(400));
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + secs - off)
}

fn time(v: &Value) -> i64 {
    opt_time(v).unwrap_or(0)
}

/// A stage's or MR's status from its parts: the first of these present wins.
fn rollup(all: impl IntoIterator<Item = PipelineStatus>) -> PipelineStatus {
    use PipelineStatus::*;
    let all: Vec<_> = all.into_iter().collect();
    [Running, Pending, Failed, Cancelled, Manual, Success]
        .into_iter()
        .find(|s| all.contains(s))
        .unwrap_or(Skipped)
}

/// `f` over `items`, eight threads at a time.
fn each<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> Result<R> + Sync) -> Result<Vec<R>> {
    let f = &f;
    let mut out = vec![];
    for chunk in items.chunks(8) {
        let rs: Vec<Result<R>> = std::thread::scope(|sc| {
            let hs: Vec<_> = chunk.iter().map(|t| sc.spawn(move || f(t))).collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for r in rs {
            out.push(r?);
        }
    }
    Ok(out)
}
