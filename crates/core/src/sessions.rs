//! Workspace sessions and their worktrees.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::git::worktree;
use crate::paths::directories;
use crate::said::Step;
use crate::settings::FileProblem;
use crate::state::AppState;

const MANIFEST: &str = "manifest.json";
pub const MAIN: &str = "main";
/// The name of `MAIN`, the repositories in their own folders.
pub const MAIN_NAME: &str = "All repositories";
pub const NEW_MISSION: &str = "New mission";

pub struct Listing {
    pub sets: Vec<Workset>,
    pub problems: Vec<FileProblem>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Workset {
    pub id: String,
    pub name: String,
    pub members: Vec<Member>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub archived: Option<i64>,
    /// Begun by `begin`, and no worktree of it is made yet: it stays hidden.
    #[serde(default)]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    awaiting_repos: bool,
    /// Its name is its first prompt's, until the agent or the owner names it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    prompted: bool,
    /// Its agent named it, not the owner.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_agent: bool,
    /// Repos taken out of the mission, so retrying preparation does not add them back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    dropped: Vec<String>,
    /// Unix milliseconds.
    #[serde(deserialize_with = "in_ms")]
    created: i64,
}

/// Missions started in 0.10 and before kept seconds.
fn in_ms<'de, D: serde::Deserializer<'de>>(d: D) -> std::result::Result<i64, D::Error> {
    let at = i64::deserialize(d)?;
    Ok(if at < 100_000_000_000 { at * 1000 } else { at })
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Member {
    pub repo: String,
    pub path: String,
    pub branch: Option<String>,
    pub base_sha: String,
    pub state: MemberState,
    #[serde(default)]
    pub stage: Stage,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub base: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    comparison_base: Option<ComparisonBase>,
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    registration: Option<PathBuf>,
    #[serde(default)]
    generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<crate::plugins::Provider>,
    /// It is being made right now, so its state is not a failure; only in a listing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub busy: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Stage {
    #[default]
    Ready,
    Pending,
    Adding,
    Copy,
    Install,
    Removing,
    Removed,
}

impl Member {
    fn bind(&mut self, registration: PathBuf) -> Result<()> {
        self.generation = Some(worktree::bind_generation(&registration)?);
        self.registration = Some(registration);
        Ok(())
    }

    /// Whether this member still owns a path that can be inspected for cleanup.
    pub fn claims_path(&self) -> bool {
        !matches!(self.stage, Stage::Pending | Stage::Removed)
    }
}

fn has_checkout_claim(core: &AppState, member: &Member) -> bool {
    member.claims_path()
        && (member.stage != Stage::Adding || provision::adding_checkout(core, member).is_some())
}

fn holds_claim(core: &AppState, manifest: &Path, member: &Member) -> bool {
    has_checkout_claim(core, member)
        || (member.stage == Stage::Adding
            && core.session_op_busy(manifest, Path::new(&member.repo)))
}

impl Workset {
    fn blank(name: String) -> Self {
        Self {
            id: crate::backend::random()[..16].into(),
            name,
            members: vec![],
            branch: None,
            archived: None,
            draft: false,
            awaiting_repos: false,
            prompted: false,
            by_agent: false,
            dropped: vec![],
            created: crate::council::record::now(),
        }
    }

    pub fn visible(&self) -> bool {
        self.archived.is_none() && !self.draft
    }

    pub fn listed(&self) -> bool {
        self.visible() && !self.tab_only()
    }

    pub fn tab_only(&self) -> bool {
        self.awaiting_repos
    }

    pub fn worktrees_gone(&self) -> bool {
        !self.members.is_empty() && self.members.iter().all(|m| m.state.is_gone())
    }

    fn add_member(&mut self, member: Member) {
        self.dropped.retain(|r| r != &member.repo);
        self.members.push(member);
        self.awaiting_repos = false;
    }

    fn drop_repo(&mut self, repo: String) {
        if !self.dropped.contains(&repo) {
            self.dropped.push(repo);
        }
    }

    pub fn default_branch(&self) -> Option<&str> {
        self.branch
            .as_deref()
            .or_else(|| self.members.first()?.branch.as_deref())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MemberState {
    Ready,
    Provisioning,
    CopyFailed,
    InstallFailed,
    Removed,
    Missing,
    Unavailable,
    Conflict,
}

impl MemberState {
    pub fn usable(self) -> bool {
        matches!(self, Self::Ready | Self::CopyFailed | Self::InstallFailed)
    }

    pub fn is_gone(self) -> bool {
        matches!(self, Self::Missing | Self::Removed)
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Ready => "Ready",
            Self::Provisioning => "Worktree not created",
            Self::CopyFailed => "Copy incomplete",
            Self::InstallFailed => "Install incomplete",
            Self::Removed | Self::Missing => "Worktree removed",
            Self::Unavailable => "Unavailable",
            Self::Conflict => "Conflict",
        }
    }
}

#[derive(Serialize, Deserialize)]
pub struct Candidate {
    pub repo: String,
    pub name: String,
    pub path: String,
    pub branch: Option<String>,
    pub refusal: Option<String>,
    pub changes: Option<usize>,
    pub outside_root: bool,
    #[serde(skip)]
    head: String,
    #[serde(skip)]
    registration: Option<PathBuf>,
}

impl Candidate {
    fn into_member(self, core: &AppState) -> Result<Member> {
        let registration = self
            .registration
            .ok_or_else(|| Error::Other("Missing worktree registration".into()))?;
        let repo = Path::new(&self.repo);
        let comparison_base = comparison_base(
            core,
            repo,
            None,
            worktree::recipe(core, repo).map(|r| r.base),
        );
        let mut member = Member {
            repo: self.repo,
            path: self.path,
            branch: self.branch,
            base_sha: self.head,
            state: MemberState::Ready,
            stage: Stage::Ready,
            error: None,
            base: None,
            comparison_base: Some(comparison_base),
            steps: vec![],
            registration: None,
            generation: None,
            provider: None,
            busy: false,
        };
        member.comparison_base = Some(member.base_here(&core.env()));
        member.bind(registration)?;
        Ok(member)
    }
}

fn root(core: &AppState) -> PathBuf {
    core.data_dir.join("workspaces")
}

pub fn chat_root(core: &AppState, workspace: &str, session: &str) -> Option<PathBuf> {
    (segment(workspace) && segment(session) && session != MAIN).then(|| {
        root(core)
            .join(workspace)
            .join("sessions")
            .join(session)
            .join("chats")
    })
}

pub fn chat_owner<'a>(core: &AppState, cwd: &'a str) -> Option<(&'a str, &'a str)> {
    let mut parts = Path::new(cwd).strip_prefix(root(core)).ok()?.iter();
    let workspace = parts.next()?.to_str()?;
    let "sessions" = parts.next()?.to_str()? else {
        return None;
    };
    let session = parts.next()?.to_str()?;
    let "chats" = parts.next()?.to_str()? else {
        return None;
    };
    let chat = parts.next()?.to_str()?;
    (segment(workspace)
        && segment(session)
        && session != MAIN
        && segment(chat)
        && parts.next().is_none())
    .then_some((workspace, session))
}

/// Every session's member worktrees, archived ones included, as (path, workspace, session).
pub fn member_paths(core: &AppState) -> Vec<(PathBuf, String, String)> {
    let mut all = vec![];
    for dir in workspace_dirs(core).into_iter().flatten() {
        let Some(ws) = dir.file_name().and_then(|n| n.to_str()).map(String::from) else {
            continue;
        };
        for set in directories(&dir.join("sessions")).unwrap_or_default() {
            if let Ok(Some(set)) = manifest(&set.join(MANIFEST)) {
                for m in set.members.iter().filter(|m| m.claims_path()) {
                    all.push((m.path.clone().into(), ws.clone(), set.id.clone()));
                }
            }
        }
    }
    all
}

pub(crate) fn workspace_folders(core: &AppState, workspace: &str) -> Vec<PathBuf> {
    if !segment(workspace) {
        return vec![];
    }
    let dir = root(core).join(workspace);
    let mut folders = vec![dir.clone()];
    for set in directories(&dir.join("sessions")).unwrap_or_default() {
        if let Ok(Some(set)) = manifest(&set.join(MANIFEST)) {
            folders.extend(
                set.members
                    .into_iter()
                    .filter(Member::claims_path)
                    .map(|m| PathBuf::from(m.path)),
            );
        }
    }
    folders
}

fn manifest(path: &Path) -> Result<Option<Workset>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let set: Workset = serde_json::from_slice(&bytes)?;
    if !segment(&set.id)
        || set.id == MAIN
        || path
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            != Some(&set.id)
    {
        return Err(Error::Other("Invalid session id".into()));
    }
    Ok(Some(set))
}

fn real(path: &Path) -> PathBuf {
    crate::os::real(path)
}

fn present(path: &Path) -> bool {
    path.join(".git").is_file()
}

/// A named session's `file` beside its manifest.
pub(crate) fn beside(core: &AppState, ws: &str, id: &str, file: &str) -> Result<PathBuf> {
    Ok(provision::path(core, ws, id)?.with_file_name(file))
}

fn segment(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

fn workspace_dirs(core: &AppState) -> Result<impl Iterator<Item = PathBuf>> {
    Ok(core
        .saved_workspaces()?
        .into_iter()
        .filter_map(|w| segment(&w.id).then(|| root(core).join(w.id))))
}

fn registration(env: &crate::env::Env, common: &Path, path: &Path) -> Option<PathBuf> {
    let git = real(&crate::git::git_dir(env, path).ok()?);
    let got_common = real(&crate::git::git_common_dir(env, path).ok()?);
    let registrations = common.join("worktrees");
    (got_common == common
        && git.parent() == Some(registrations.as_path())
        && fs::read_to_string(git.join("gitdir"))
            .is_ok_and(|link| real(&git.join(link.trim_end())) == real(&path.join(".git"))))
    .then_some(git)
}

fn member_registration(
    env: &crate::env::Env,
    common: &Path,
    path: &Path,
    member: &Member,
    tree: &worktree::Linked,
) -> Option<PathBuf> {
    let current = registration(env, common, path)?;
    if member
        .registration
        .as_ref()
        .is_some_and(|recorded| recorded != &current)
    {
        return None;
    }
    let matches = match &member.generation {
        Some(id) => worktree::generation(&current).as_ref() == Some(id),
        // Older manifests also need the branch they last recorded.
        None => {
            member.branch == tree.branch
                && (member.stage != Stage::Adding
                    || (member.base_sha == tree.head && worktree::generation(&current).is_none()))
        }
    };
    matches.then_some(current)
}

fn owned(core: &AppState, except: Option<&str>) -> Result<HashMap<PathBuf, String>> {
    let mut owned = HashMap::new();
    for dir in workspace_dirs(core)? {
        for dir in directories(&dir.join("sessions"))? {
            let file = dir.join(MANIFEST);
            if let Some(set) = manifest(&file)?
                && Some(set.id.as_str()) != except
            {
                for member in set
                    .members
                    .into_iter()
                    .filter(|m| holds_claim(core, &file, m))
                {
                    owned.insert(real(Path::new(&member.path)), set.name.clone());
                    if let Some(registration) = member.registration {
                        owned.insert(registration, set.name.clone());
                    }
                }
            }
        }
    }
    Ok(owned)
}

pub(crate) fn require_free(core: &AppState, path: &Path) -> Result<()> {
    let claims = owned(core, None)?;
    let owner = claims.get(&real(path)).or_else(|| {
        if !present(path) {
            return None;
        }
        let git = crate::git::git_dir(&core.env(), path).ok()?;
        claims.get(&real(&git))
    });
    if let Some(owner) = owner {
        return Err(Error::Other(format!(
            "{} belongs to the mission {owner}.",
            path.display()
        )));
    }
    Ok(())
}

/// Lets git forget the gone worktree that still holds `branch`, unless a mission but `except` claims it.
pub(crate) fn free_branch(
    core: &AppState,
    except: Option<&str>,
    repo: &Path,
    branch: &str,
) -> Result<()> {
    let Some(gone) = worktree::gone_holder(&core.env(), repo, branch)? else {
        return Ok(());
    };
    if let Some(owner) = owned(core, except)?.get(&real(&gone)) {
        return Err(Error::Other(format!(
            "{branch} is in the worktree of the mission {owner}, whose folder is not there now."
        )));
    }
    worktree::forget(core, repo, &gone)
}

fn require_workspace(core: &AppState, workspace: &str) -> Result<crate::settings::Workspace> {
    if segment(workspace)
        && let Some(workspace) = core
            .saved_workspaces()?
            .into_iter()
            .find(|w| w.id == workspace)
    {
        return Ok(workspace);
    }
    Err(Error::Other(format!("No workspace {workspace}")))
}

fn lock_file(core: &AppState) -> Result<File> {
    fs::create_dir_all(&core.config_dir)?;
    Ok(File::options()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(core.config_dir.join(".sessions.lock"))?)
}

pub(crate) struct Lock {
    _file: File,
}

pub(crate) fn lock(core: &AppState) -> Result<Lock> {
    let _file = lock_file(core)?;
    _file.lock()?;
    Ok(Lock { _file })
}

pub fn adopt(core: &AppState, workspace: &str, label: &str, paths: &[String]) -> Result<Workset> {
    let name = name(label)?;
    let _lock = lock(core)?;
    let selected: HashSet<_> = paths.iter().map(|p| real(Path::new(p))).collect();
    if selected.is_empty() || selected.len() != paths.len() {
        return Err(Error::Other("Select distinct linked worktrees".into()));
    }
    let rows = candidates_for(core, workspace, Some(&selected))?;
    if rows.len() != selected.len() {
        return Err(Error::Other(
            "Select linked worktrees of this workspace".into(),
        ));
    }
    let mut repos = HashSet::new();
    let mut members = vec![];
    for row in rows {
        if let Some(reason) = row.refusal {
            return Err(Error::Other(format!("{}: {reason}", row.path)));
        }
        crate::knowledge::require_writable(core, Path::new(&row.repo))?;
        if !repos.insert(real(Path::new(&row.repo))) {
            return Err(Error::Other("Select one worktree per repository".into()));
        }
        members.push(row.into_member(core)?);
    }
    let set = Workset {
        id: crate::backend::random()[..16].into(),
        name,
        members,
        branch: None,
        archived: None,
        draft: false,
        awaiting_repos: false,
        prompted: false,
        by_agent: false,
        dropped: vec![],
        created: crate::council::record::now(),
    };
    let parent = root(core).join(workspace).join("sessions");
    fs::create_dir_all(&parent)?;
    let dir = parent.join(&set.id);
    fs::create_dir(&dir)?;
    crate::store::atomic(&dir.join(MANIFEST), &serde_json::to_vec_pretty(&set)?)?;
    let told = provision::told(&set);
    crate::logger::info(
        "mission",
        format!("{told} begins, of worktrees that were there"),
    );
    Ok(set)
}

pub mod acceptance;
mod base;
mod beginning;
mod candidates;
mod delete;
pub mod finish;
pub mod ledger;
mod listing;
mod naming;
mod overlap;
mod provision;
pub mod tasks;
pub use base::ComparisonBase;
use base::comparison_base;
pub use beginning::{Beginning, Planned, begin_worktrees, fetch_warnings, plan_beginning};
use candidates::candidates_for;
pub use candidates::{candidates, repo_candidates};
pub use delete::{Plan, Row, Tree, delete_checkouts, delete_preview, delete_record};
pub use listing::{LinkedTrees, list, list_all, list_for};
use listing::{Placed, collect_manifests, read_worksets};
use naming::name;
pub use naming::{Named, name_by_prompt, name_mission, rename, waits_for_name};
pub use overlap::{Conflict, Overlap, overlaps, suggest_merge_order};
pub use provision::*;

#[cfg(test)]
mod tests;
