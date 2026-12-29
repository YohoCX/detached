use std::collections::HashSet;
use std::sync::Arc;

use detached_core::docs::Docs;
use detached_core::env::Env;
use detached_core::processes::Agents;
use detached_core::skills::Skill;
use detached_core::state::AppState;
use detached_core::types::{MergeRequest, RepoInfo, RepoStatus};

use super::super::gql::Selection;
use super::text;
use crate::inbox::{Inbox, Watch};

/// A scoped snapshot with the backend handles for git and repo store reads.
#[derive(Default)]
pub struct Snap {
    pub repos: Vec<RepoSnap>,
    pub knowledge: Vec<RepoInfo>,
    pub catalog: Option<String>,
    pub awaiting_repos: Vec<detached_core::sessions::Member>,
    pub session_needs_repos: bool,
    pub current: Option<String>,
    pub sessions: Vec<SessionSnap>,
    pub councils: Vec<CouncilSnap>,
    pub council_disk: Option<CouncilDisk>,
    pub env: Option<Env>,
    pub core: Option<Arc<AppState>>,
    /// Whether this run may ask a server; one that may not says `Need::Server`.
    pub asks: bool,
    pub workspace: Option<String>,
    pub allow_plugins: bool,
    pub gate_logs: bool,
    /// When set, limits `Repo.mr(number)` to that MR alone (Some(None) hides all MRs).
    pub subject_mr: Option<Option<u64>>,
    /// `None` denies all plugin reads; `Some(ws)` resolves plugins in that workspace.
    pub plugins_ws: Option<Option<String>>,
    /// The asking session's messages, group members, and active watches.
    pub inbox: Arc<Inbox>,
    pub group: Vec<String>,
    pub watches: Vec<Watch>,
    /// Active skills across the session's sources; None until asked for and loaded.
    pub skills: Option<Result<Vec<Skill>, String>>,
    /// Every known agent's readiness and cached models; None until `Agents` has loaded.
    pub agents: Option<Vec<AgentSnap>>,
}

pub struct AgentSnap {
    pub provider: String,
    pub name: String,
    pub ready: bool,
    pub why: Option<String>,
    pub models: Vec<AgentModelSnap>,
    pub limits_supported: bool,
}

pub struct AgentModelSnap {
    pub id: String,
    pub label: String,
    pub efforts: Vec<String>,
}

pub enum CouncilDisk {
    Owner,
    Askers(Vec<String>),
}

pub struct CouncilSnap {
    pub run: String,
    pub repo: String,
    pub mode: String,
    pub stage: Option<String>,
    /// Name, role, model and state.
    pub participants: Vec<[String; 4]>,
    pub findings: Vec<FindingSnap>,
}

pub struct FindingSnap {
    pub id: String,
    pub severity: String,
    pub file: String,
    pub line: u32,
    pub title: String,
    pub body: String,
    pub verdict: Option<String>,
}

pub(super) fn load_disk_councils(snap: &Snap, set: &[Selection<'_>]) -> Vec<CouncilSnap> {
    let fields: Vec<_> = set
        .iter()
        .filter_map(|s| match s {
            Selection::Field(f) if f.name == "councils" => Some(f.arguments.as_slice()),
            _ => None,
        })
        .collect();
    let (Some(disk), Some(core)) = (&snap.council_disk, snap.core.as_deref()) else {
        return Vec::new();
    };
    if fields.is_empty() {
        return Vec::new();
    }
    let want_runs: Option<HashSet<&str>> = fields.iter().map(|&a| text(a, "run")).collect();
    let want_repos: Option<HashSet<&str>> = fields.iter().map(|&a| text(a, "repo")).collect();
    let mut seen: HashSet<(String, String)> = snap
        .councils
        .iter()
        .map(|p| (p.repo.clone(), p.run.clone()))
        .collect();
    let mut seen_dirs = HashSet::new();
    let mut out = Vec::new();
    for repo in snap
        .repos
        .iter()
        .map(|r| r.info.path.as_str())
        .filter(|r| want_repos.as_ref().is_none_or(|w| w.contains(*r)))
    {
        let Ok(list) =
            detached_core::council::run::records_view(core, std::path::Path::new(repo), true)
        else {
            continue;
        };
        for (_, run, dir) in list {
            if want_runs
                .as_ref()
                .is_some_and(|w| !w.contains(run.as_str()))
                || !seen_dirs.insert(dir.clone())
            {
                continue;
            }
            let Ok(events) = detached_core::council::record::read(&dir) else {
                continue;
            };
            let state = detached_core::council::record::State::replay(&events);
            let run_repo = state
                .started
                .as_ref()
                .map_or(repo, |s| s.subject.repo.as_str());
            let allowed = match disk {
                CouncilDisk::Owner => true,
                CouncilDisk::Askers(askers) => {
                    snap.repos.iter().any(|r| r.info.path == run_repo)
                        && state.askers.iter().any(|a| askers.contains(a))
                }
            };
            if state.ended.is_none()
                || want_repos.as_ref().is_some_and(|w| !w.contains(run_repo))
                || !allowed
                || !seen.insert((run_repo.to_owned(), run.clone()))
            {
                continue;
            }
            let mode = state
                .started
                .as_ref()
                .map(|s| s.mode.clone())
                .unwrap_or_default();
            out.push(super::super::council_snap(
                run,
                run_repo.to_owned(),
                mode,
                &state,
                None,
            ));
        }
    }
    out
}

pub struct RepoSnap {
    pub info: RepoInfo,
    /// None while it loads.
    pub status: Option<Result<RepoStatus, String>>,
    /// By whether they are the open ones alone; a list not here was not asked for yet.
    pub mrs: Vec<(bool, Result<Vec<MergeRequest>, String>)>,
    /// The ones that load; None until asked for and loaded.
    pub skills: Option<Result<Vec<Skill>, String>>,
    /// None until asked for and loaded.
    pub docs: Option<Result<Docs, String>>,
    /// The definitions that load; None until asked for and loaded.
    pub processes: Option<Result<Vec<ProcSnap>, String>>,
}

pub struct ProcSnap {
    pub name: String,
    pub command: String,
    pub agents: Agents,
    pub state: &'static str,
    pub exit: Option<i32>,
    pub ready: Option<bool>,
    /// Why not, where its owner closed it to agents.
    pub log: Result<Vec<String>, String>,
}

pub struct SessionSnap {
    pub id: String,
    pub provider: String,
    pub model: Option<String>,
    pub title: Option<String>,
    pub state: &'static str,
    pub repo: String,
}

/// What a field found not loaded.
#[derive(Clone, Debug, PartialEq)]
pub enum Need {
    Status(String),
    Mrs(String, bool),
    Skills(String),
    SessionSkills,
    Docs(String),
    Processes(String),
    Agents,
    Server,
}
