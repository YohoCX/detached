//! Fake GitLab (under `/gitlab`), GitHub Enterprise (under `/ghe`), and Jira (`/jira-cloud`,
//! `/jira-dc`) APIs for tests, seeded by `POST /reset` or [`Forge::reset`]. `GET /__requests`
//! lists every API request since the reset (method and decoded path, no query), `GET /__writes`
//! the non-GET ones with their bodies except GraphQL queries; `POST /__delay {ms}` slows API
//! replies and git's files. A project seeded with `git` serves that bare repo over git's dumb HTTP.

mod ghe;
mod gitlab;
mod http;
pub mod jira;
mod mrs;
mod seed;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;
use std::{io, mem};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use http::{Reply, Req, decode};
pub use jira::{
    JiraBoardColumnSeed, JiraBoardSeed, JiraCommentSeed, JiraIssueSeed, JiraProjectSeed, JiraSeed,
    JiraSprintSeed, JiraTransitionSeed, JiraUserFieldSeed,
};
pub use seed::*;

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Request {
    pub method: String,
    pub path: String,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Write {
    pub method: String,
    pub path: String,
    /// `Null` when the request had none.
    pub body: Value,
}

/// The fake on a local port; dropping it stops the server.
pub struct Forge {
    addr: SocketAddr,
    state: Arc<Mutex<State>>,
    stop: Arc<AtomicBool>,
    accept: Option<JoinHandle<()>>,
}

impl Forge {
    /// Serves on a free port.
    pub fn start() -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let addr = listener.local_addr()?;
        let origin = format!("http://{addr}");
        let state = Arc::new(Mutex::new(State {
            origin,
            ..State::default()
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let (s, halt) = (state.clone(), stop.clone());
        let accept = thread::spawn(move || {
            for conn in listener.incoming() {
                if halt.load(Ordering::SeqCst) {
                    break;
                }
                let Ok(conn) = conn else { continue };
                let s = s.clone();
                thread::spawn(move || {
                    let reply = match http::read(&conn) {
                        Ok(req) => handle(&s, &req),
                        Err(e) => Reply::json(400, json!({ "message": e.to_string() })),
                    };
                    let _ = http::send(&conn, reply);
                });
            }
        });
        Ok(Self {
            addr,
            state,
            stop,
            accept: Some(accept),
        })
    }

    /// `http://127.0.0.1:<port>`, where the control routes are.
    pub fn url(&self) -> String {
        format!("http://{}", self.addr)
    }

    /// The base URL of a GitLab account on the fake.
    pub fn gitlab(&self) -> String {
        format!("{}/gitlab", self.url())
    }

    /// The base URL of a GitHub Enterprise account on the fake.
    pub fn ghe(&self) -> String {
        format!("{}/ghe", self.url())
    }

    /// The base URL of a Jira Cloud account on the fake.
    pub fn jira_cloud(&self) -> String {
        format!("{}/jira-cloud", self.url())
    }

    /// The base URL of a Jira Data Center account on the fake.
    pub fn jira_dc(&self) -> String {
        format!("{}/jira-dc", self.url())
    }

    pub fn seed_jira(&self, seed: JiraSeed) {
        lock(&self.state).jira = seed;
    }

    /// Replaces the data once no request is between being counted and being answered, so one
    /// counted before the reset never answers from the new seed.
    pub fn reset(&self, seed: Seed) {
        loop {
            let mut s = lock(&self.state);
            if s.answering == 0 {
                return s.reset(seed);
            }
            drop(s);
            std::thread::yield_now();
        }
    }

    pub fn requests(&self) -> Vec<Request> {
        lock(&self.state).requests.clone()
    }

    pub fn writes(&self) -> Vec<Write> {
        lock(&self.state).writes.clone()
    }

    /// Grows a job's log and sets its status if given, as `POST /__append`; panics without the job.
    pub fn append(&self, forge: Kind, path: &str, job: u64, text: &str, status: Option<Status>) {
        let found = mrs::append(&mut lock(&self.state), forge, path, job, text, status);
        assert!(found, "no job {job} in {path}");
    }

    /// Slows each API reply by `ms`, as `POST /__delay`.
    pub fn delay(&self, ms: u64) {
        lock(&self.state).delay = ms;
    }

    /// Holds back what is asked under a path with these words, until another call with None.
    pub fn holds(&self, path: Option<&str>) {
        lock(&self.state).held = path.map(Into::into);
    }

    /// Fails API paths containing `part` with 500; empty clears it.
    pub fn fail(&self, part: &str) {
        lock(&self.state).fail = part.into();
    }

    /// Answers changes with 502 and does not make them, while `on`.
    pub fn breaks(&self, on: bool) {
        lock(&self.state).broken = on;
    }

    /// Answers API requests with 429 and `Retry-After: secs` while `secs > 0`.
    pub fn rate_limit(&self, secs: u64) {
        lock(&self.state).rate_limit = secs;
    }

    /// When true, GitLab `/trace` ignores `Range` headers and replies 200 with the full log.
    pub fn set_ignore_range(&self, ignore: bool) {
        lock(&self.state).ignore_range = ignore;
    }

    /// Asks `user` for a review of a merge request.
    pub fn ask_review(&self, forge: Kind, path: &str, mr: u64, user: &str) {
        let mut s = lock(&self.state);
        let mut projects = s.projects.iter();
        let p = projects.position(|p| p.forge == forge && p.path == path);
        let live = s.live.entry((p.expect("project exists"), mr)).or_default();
        live.reviewers.push(user.into());
    }

    /// Whether a merge request on GitLab asks to be squashed and to delete its branch.
    pub fn ask_tidy(&self, path: &str, mr: u64, tidy: bool) {
        let mut s = lock(&self.state);
        let mut projects = s.projects.iter();
        let p = projects.position(|p| p.forge == Kind::Gitlab && p.path == path);
        s.live
            .entry((p.expect("project exists"), mr))
            .or_default()
            .tidy = tidy;
    }

    /// Sets the GitLab project's `merge_method` (`"merge"`, `"rebase_merge"`, `"ff"`).
    pub fn set_merge_method(&self, path: &str, method: &str) {
        let mut s = lock(&self.state);
        let p = s
            .projects
            .iter()
            .position(|p| p.forge == Kind::Gitlab && p.path == path)
            .expect("project exists");
        s.merge_method.insert(p, method.into());
    }

    /// Sets the GitHub project's `allow_rebase_merge` flag.
    pub fn set_allow_rebase_merge(&self, path: &str, allow: bool) {
        let mut s = lock(&self.state);
        let p = s
            .projects
            .iter()
            .position(|p| p.forge == Kind::Ghe && p.path == path)
            .expect("project exists");
        s.allow_rebase_merge.insert(p, allow);
    }

    /// Sets optional MR metadata (labels, conflicts, required approvals) without changing the seed.
    pub fn set_mr_meta(
        &self,
        forge: Kind,
        path: &str,
        mr: u64,
        labels: Vec<String>,
        conflicts: bool,
        approvals_required: Option<u32>,
    ) {
        let mut s = lock(&self.state);
        let p = s
            .projects
            .iter()
            .position(|p| p.forge == forge && p.path == path)
            .expect("project exists");
        let l = s.live.entry((p, mr)).or_default();
        l.labels = labels;
        l.conflicts = conflicts;
        l.approvals_required = approvals_required;
    }

    /// Marks a GitLab job as `allow_failure` without changing the seed.
    pub fn set_allow_failure(&self, path: &str, job: u64, on: bool) {
        let mut s = lock(&self.state);
        let p = s
            .projects
            .iter()
            .position(|p| p.forge == Kind::Gitlab && p.path == path)
            .expect("project exists");
        match on {
            true => _ = s.allow_failure.insert((p, job)),
            false => _ = s.allow_failure.remove(&(p, job)),
        }
    }

    /// Sets optional issue metadata (state, labels) without changing the seed.
    pub fn set_issue_meta(
        &self,
        forge: Kind,
        path: &str,
        issue: u64,
        state: Option<String>,
        labels: Vec<String>,
    ) {
        let mut s = lock(&self.state);
        let p = s
            .projects
            .iter()
            .position(|p| p.forge == forge && p.path == path)
            .expect("project exists");
        s.issue_meta
            .insert((p, issue), mrs::IssueMeta { state, labels });
    }
}

impl Drop for Forge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        // Wakes the accept loop so it sees `stop` and drops the listener.
        if TcpStream::connect(self.addr).is_ok()
            && let Some(accept) = self.accept.take()
        {
            let _ = accept.join();
        }
    }
}

#[derive(Default)]
pub(crate) struct State {
    pub origin: String,
    pub user: String,
    pub projects: Vec<Project>,
    /// Per project, each branch's SHA; reset takes them from the MRs' target and source.
    pub branches: Vec<BTreeMap<String, String>>,
    pub requests: Vec<Request>,
    pub writes: Vec<Write>,
    pub delay: u64,
    held: Option<String>,
    fail: String,
    broken: bool,
    rate_limit: u64,
    /// The last id given to a new pipeline, job or review.
    pub next: u64,
    /// By project index and MR number.
    pub live: BTreeMap<(usize, u64), mrs::Live>,
    /// By project index and issue number.
    pub issue_meta: BTreeMap<(usize, u64), mrs::IssueMeta>,
    /// GitLab jobs marked `allow_failure`, by project index and job id.
    pub allow_failure: BTreeSet<(usize, u64)>,
    /// GitLab project `merge_method` overrides by project index.
    pub merge_method: BTreeMap<usize, String>,
    /// GitHub project `allow_rebase_merge` overrides by project index.
    pub allow_rebase_merge: BTreeMap<usize, bool>,
    pub jira: JiraSeed,
    /// When true, GitLab `/trace` ignores `Range` headers and replies 200.
    pub ignore_range: bool,
    /// Requests counted and still waiting out `delay` before their answer.
    answering: usize,
}

impl State {
    fn reset(&mut self, seed: Seed) {
        let origin = mem::take(&mut self.origin);
        let jira = mem::take(&mut self.jira);
        let branches = seed.projects.iter().map(|p| {
            let mut b = BTreeMap::new();
            for m in &p.mrs {
                b.insert(m.target_branch.clone(), m.base_sha.clone());
                b.insert(m.source_branch.clone(), m.head_sha.clone());
            }
            b
        });
        *self = State {
            origin,
            user: seed.user,
            branches: branches.collect(),
            projects: seed.projects,
            next: 1000,
            jira,
            ..State::default()
        };
    }
}

fn lock(state: &Mutex<State>) -> MutexGuard<'_, State> {
    state.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The state again once an answer under `path` may go.
fn slowed<'a>(
    s: MutexGuard<'_, State>,
    state: &'a Mutex<State>,
    path: &str,
) -> MutexGuard<'a, State> {
    let mut delay = Duration::from_millis(s.delay);
    drop(s);
    loop {
        thread::sleep(delay);
        let s = lock(state);
        if !s.held.as_ref().is_some_and(|held| path.contains(held)) {
            return s;
        }
        delay = Duration::from_millis(5);
    }
}

fn handle(state: &Mutex<State>, req: &Req) -> Reply {
    let ok = || Reply::json(200, Value::Null);
    let mut s = lock(state);
    match (req.method.as_str(), req.path.as_str()) {
        (_, "/health") => return Reply::json(200, json!({ "projects": s.projects.len() })),
        (_, "/__requests") => return Reply::json(200, json!(s.requests)),
        (_, "/__writes") => return Reply::json(200, json!(s.writes)),
        ("POST", "/__delay") => {
            s.delay = req.body["ms"].as_u64().unwrap_or(0);
            return ok();
        }
        ("POST", "/reset") => {
            return match Seed::deserialize(&req.body) {
                Ok(seed) => {
                    s.reset(seed);
                    ok()
                }
                Err(e) => Reply::json(400, json!({ "message": e.to_string() })),
            };
        }
        _ => {}
    }
    if req.path.contains(".git/") {
        s = slowed(s, state, &req.path);
    }
    if let Some(r) = mrs::control(&mut s, req) {
        return r;
    }
    let missing = || Reply::json(404, json!({ "message": "404 Not Found" }));
    let under = |prefix| req.path.strip_prefix(prefix).filter(|r| r.starts_with('/'));
    enum JiraKind {
        Api,
        Agile,
        Avatar,
    }
    let jira_match = under("/jira-cloud/rest/api/3")
        .map(|r| (true, JiraKind::Api, r))
        .or_else(|| under("/jira-dc/rest/api/2").map(|r| (false, JiraKind::Api, r)))
        .or_else(|| under("/jira-cloud/rest/agile/1.0").map(|r| (true, JiraKind::Agile, r)))
        .or_else(|| under("/jira-dc/rest/agile/1.0").map(|r| (false, JiraKind::Agile, r)))
        .or_else(|| under("/jira-cloud/avatar").map(|r| (true, JiraKind::Avatar, r)))
        .or_else(|| under("/jira-dc/avatar").map(|r| (false, JiraKind::Avatar, r)));
    if let Some((cloud, kind, rest)) = jira_match {
        let path = decode(&req.path);
        s.requests.push(Request {
            method: req.method.clone(),
            path: path.clone(),
        });
        s.answering += 1;
        let mut s = slowed(s, state, &req.path);
        s.answering -= 1;
        if !jira::check_auth(&s.jira, cloud, req) {
            return Reply::json(401, json!({ "errorMessages": ["Unauthorized"] }));
        }
        if !s.fail.is_empty() && path.contains(&s.fail) {
            return Reply::json(
                500,
                json!({ "errorMessages": ["500 Internal Server Error"] }),
            );
        }
        if req.method != "GET" {
            let (method, body) = (req.method.clone(), req.body.clone());
            s.writes.push(Write { method, path, body });
        }
        let origin = s.origin.clone();
        return match kind {
            JiraKind::Agile => jira::route_agile(&mut s.jira, &origin, cloud, req, rest),
            JiraKind::Api => jira::route(&mut s.jira, &origin, cloud, req, rest),
            JiraKind::Avatar => jira::route_avatar(req, rest),
        };
    }
    let (gl, gh, glq) = (
        under("/gitlab/api/v4"),
        under("/ghe/api"),
        req.path == "/gitlab/api/graphql",
    );
    if gl.is_none() && gh.is_none() && !glq {
        return missing();
    }
    let path = decode(&req.path);
    s.requests.push(Request {
        method: req.method.clone(),
        path: path.clone(),
    });
    s.answering += 1;
    let mut s = slowed(s, state, &req.path);
    s.answering -= 1;
    if gh.is_some() && req.header("authorization") != Some("Bearer ghe-token") {
        return Reply::json(401, json!({ "message": "Bad credentials" }));
    }
    if gh.is_none() && req.header("private-token") != Some("gitlab-token") {
        return Reply::json(401, json!({ "message": "401 Unauthorized" }));
    }
    if !s.fail.is_empty() && path.contains(&s.fail) {
        return Reply::json(500, json!({ "message": "500 Internal Server Error" }));
    }
    if s.rate_limit > 0 {
        let mut r = Reply::json(429, json!({ "message": "429 Too Many Requests" }));
        r.headers.push(("Retry-After", s.rate_limit.to_string()));
        return r;
    }
    let query = req.body["query"]
        .as_str()
        .is_some_and(|q| q.starts_with("query"));
    if req.method != "GET" && !query {
        if s.broken {
            return Reply::json(502, json!({ "message": "Bad gateway" }));
        }
        let (method, body) = (req.method.clone(), req.body.clone());
        s.writes.push(Write { method, path, body });
    }
    match (gl, gh) {
        (Some(rest), _) => gitlab::route(&mut s, req, rest),
        (_, Some(rest)) => ghe::route(&mut s, req, rest),
        _ if req.method == "POST" => {
            mrs::graphql(&mut s, Kind::Gitlab, req).unwrap_or_else(missing)
        }
        _ => missing(),
    }
}
