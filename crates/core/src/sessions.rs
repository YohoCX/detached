//! Workspace sessions and their worktrees.

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::council::{fix, run};
use crate::error::{Error, Result};
use crate::git::worktree;
use crate::paths::directories;
use crate::settings::FileProblem;
use crate::state::AppState;
use crate::types::RepoInfo;

const MANIFEST: &str = "manifest.json";
pub const MAIN: &str = "main";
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
    #[serde(default)]
    pub draft: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    awaiting_repos: bool,
    created: i64,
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
    pub steps: Vec<String>,
    #[serde(default)]
    registration: Option<PathBuf>,
    #[serde(default)]
    generation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    provider: Option<crate::plugins::Provider>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum ComparisonBase {
    Selected {
        reference: String,
        sha: std::result::Result<String, String>,
    },
    Unavailable(String),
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
    pub fn has_provider(&self) -> bool {
        self.provider.is_some()
    }

    pub fn base_ref(&self) -> ComparisonBase {
        self.comparison_base.clone().unwrap_or_else(|| {
            if self.base_sha.is_empty() {
                ComparisonBase::Unavailable("No comparison base was recorded".into())
            } else {
                ComparisonBase::Selected {
                    reference: self.base_sha.chars().take(7).collect(),
                    sha: Ok(self.base_sha.clone()),
                }
            }
        })
    }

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

fn comparison_base(
    core: &AppState,
    repo: &Path,
    base: Option<&str>,
    recipe_base: Result<Option<String>>,
) -> ComparisonBase {
    let env = core.env();
    let reference = match base {
        Some(base) => {
            if base.starts_with("origin/")
                && let Ok(sha) = worktree::sha(&env, repo, &format!("refs/remotes/{base}"))
            {
                return ComparisonBase::Selected {
                    reference: base.into(),
                    sha: Ok(sha),
                };
            }
            Ok(base.into())
        }
        None => recipe_base.and_then(|base| match base {
            Some(base) => worktree::recipe_base(&env, repo, &base),
            None => Ok("refs/remotes/origin/HEAD".into()),
        }),
    };
    match reference {
        Ok(reference) => ComparisonBase::Selected {
            sha: worktree::sha(&env, repo, &reference).map_err(|e| e.to_string()),
            reference: reference.trim_start_matches("refs/remotes/").into(),
        },
        Err(error) => ComparisonBase::Unavailable(error.to_string()),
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
        self.members.push(member);
        self.awaiting_repos = false;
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
            Self::Removed => "Removed",

            Self::Missing => "Missing",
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
        };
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

fn segment(id: &str) -> bool {
    !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
}

pub fn list(core: &AppState, workspace: &str) -> Result<Listing> {
    list_for(core, workspace, &core.list_repos(workspace))
}

pub fn list_for(core: &AppState, workspace: &str, attached: &[RepoInfo]) -> Result<Listing> {
    list_worksets(core, workspace, attached, true)
}

fn list_worksets(
    core: &AppState,
    workspace: &str,
    attached: &[RepoInfo],
    migrate: bool,
) -> Result<Listing> {
    if !segment(workspace) {
        return Err(Error::Other("Invalid workspace id".into()));
    }
    let attached = attached
        .iter()
        .filter(|r| r.worktree_of.is_none())
        .map(|r| real(Path::new(&r.path)))
        .collect();
    read_worksets(core, Some(workspace), attached, migrate)
}

fn read_worksets(
    core: &AppState,
    workspace: Option<&str>,
    attached: HashSet<PathBuf>,
    migrate: bool,
) -> Result<Listing> {
    let migration_lock = migrate
        .then(|| lock_file(core).ok().filter(|file| file.try_lock().is_ok()))
        .flatten();
    let mut manifests = vec![];
    let mut problems = vec![];
    let mut problem = |file, error: Error| {
        problems.push(FileProblem {
            file,
            error: error.to_string(),
            backup: None,
        })
    };
    for dir in workspace_dirs(core)? {
        let parent = dir.join("sessions");
        match directories(&parent) {
            Ok(dirs) => {
                for path in dirs.into_iter().map(|p| p.join(MANIFEST)) {
                    match manifest(&path) {
                        Ok(Some(set)) => manifests.push((dir.clone(), set)),
                        Ok(None) => {}
                        Err(error) => problem(path, error),
                    }
                }
            }
            Err(error) => problem(parent, error),
        }
    }
    manifests.sort_by(|(x, a), (y, b)| (a.created, &a.id, x).cmp(&(b.created, &b.id, y)));
    let env = core.env();
    let mut repos = HashMap::new();
    let mut claimed = HashSet::new();
    let mut sets = vec![];
    for (dir, mut set) in manifests {
        let here = workspace.is_none_or(|id| dir.file_name().is_some_and(|n| n == id));
        let manifest_path = dir.join("sessions").join(&set.id).join(MANIFEST);
        let mut migrations = vec![];
        for (i, member) in set.members.iter_mut().enumerate() {
            let path = real(Path::new(&member.path));
            if !holds_claim(core, &manifest_path, member) {
                if member.stage == Stage::Adding {
                    member.stage = Stage::Pending;
                    member.state = MemberState::Provisioning;
                }
                continue;
            }
            let first = claimed.insert(path.clone());
            if !here {
                continue;
            }
            if member.stage == Stage::Adding && !present(&path) {
                member.state = if first {
                    MemberState::Provisioning
                } else {
                    MemberState::Conflict
                };
                continue;
            }
            member.state = if !first {
                MemberState::Conflict
            } else if !attached.contains(&real(Path::new(&member.repo))) {
                MemberState::Unavailable
            } else if !present(&path) {
                MemberState::Missing
            } else {
                match repos.entry(member.repo.clone()).or_insert_with(|| {
                    let repo = Path::new(&member.repo);
                    Ok::<_, Error>((
                        real(&run::common(core, repo)?),
                        worktree::linked(&env, repo)?,
                    ))
                }) {
                    Err(_) => MemberState::Unavailable,
                    Ok((common, trees)) => match trees
                        .iter()
                        .find(|t| t.prunable.is_none() && real(&t.path) == path)
                    {
                        Some(tree) => {
                            if let Some(registration) =
                                member_registration(&env, common, &path, member, tree)
                            {
                                if member.generation.is_none() && member.stage != Stage::Adding {
                                    migrations.push((i, registration.clone()));
                                }
                                member.registration = Some(registration);
                                member.branch.clone_from(&tree.branch);
                                match member.stage {
                                    Stage::Adding | Stage::Copy => MemberState::CopyFailed,
                                    Stage::Install => MemberState::InstallFailed,
                                    _ => MemberState::Ready,
                                }
                            } else {
                                MemberState::Unavailable
                            }
                        }
                        None => MemberState::Missing,
                    },
                }
            };
            if member.stage == Stage::Removing && member.state == MemberState::Missing {
                member.stage = Stage::Removed;
                member.state = MemberState::Removed;
            }
        }
        if here {
            if migration_lock.is_some() && !migrations.is_empty() {
                let file = manifest_path;
                let persist = || -> Result<()> {
                    if let Some(mut saved) = manifest(&file)? {
                        for (i, registration) in migrations {
                            saved.members[i].bind(registration)?;
                            set.members[i]
                                .generation
                                .clone_from(&saved.members[i].generation);
                        }
                        crate::store::atomic(&file, &serde_json::to_vec_pretty(&saved)?)?;
                    }
                    Ok(())
                };
                if let Err(error) = persist() {
                    problem(file, error);
                }
            }
            if set.draft && set.members.iter().any(|m| m.state.usable()) {
                set.draft = false;
            }
            if !set.draft {
                sets.push(set);
            }
        }
    }
    Ok(Listing { sets, problems })
}

fn workspace_dirs(core: &AppState) -> Result<impl Iterator<Item = PathBuf>> {
    Ok(core
        .saved_workspaces()?
        .into_iter()
        .filter_map(|w| segment(&w.id).then(|| root(core).join(w.id))))
}

fn registration(env: &crate::env::Env, common: &Path, path: &Path) -> Option<PathBuf> {
    use crate::git::runner::{Kind, out};
    let args = [
        "rev-parse",
        "--path-format=absolute",
        "--git-dir",
        "--git-common-dir",
    ];
    let dirs = out(env, path, &args, Kind::Read).ok()?;
    let mut dirs = dirs.lines().map(|s| real(Path::new(s)));
    let git = dirs.next()?;
    let registrations = common.join("worktrees");
    (dirs.next().as_deref() == Some(common)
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
            "{} belongs to {owner}. Manage it in Sessions.",
            path.display()
        )));
    }
    Ok(())
}

pub fn candidates(core: &AppState, workspace: &str) -> Result<Vec<Candidate>> {
    candidates_for(core, workspace, None)
}

fn candidates_for(
    core: &AppState,
    workspace: &str,
    selected: Option<&HashSet<PathBuf>>,
) -> Result<Vec<Candidate>> {
    let env = core.env();
    let owned = owned(core, None)?;
    let council_trees = real(&core.data_dir.join("trees"));
    let repos = core.repos_of(&require_workspace(core, workspace)?);
    let mut rows = vec![];
    let mut seen = HashSet::new();
    for RepoInfo {
        path,
        name,
        folder,
        read_only,
        ..
    } in repos.iter().filter(|r| r.worktree_of.is_none())
    {
        let repo = Path::new(path);
        if !seen.insert(real(repo)) {
            continue;
        }
        let Ok(trees) = worktree::linked(&env, repo) else {
            continue;
        };
        let trees: Vec<_> = trees
            .into_iter()
            .filter(|t| selected.is_none_or(|s| s.contains(&real(&t.path))))
            .collect();
        if trees.is_empty() {
            continue;
        }
        let common = real(&run::common(core, repo)?);
        let records = fix::worktrees(&common);
        let managed = real(&worktree::root(&core.data_dir, repo, Path::new(folder)));
        for tree in trees {
            let actual = real(&tree.path);
            let registration = (tree.prunable.is_none() && present(&actual))
                .then(|| registration(&env, &common, &actual))
                .flatten();
            let valid = registration.is_some();
            let refusal = if *read_only {
                Some("Read-only knowledge base repository".into())
            } else if actual.starts_with(&council_trees) {
                Some("A Council run's worktree".into())
            } else if let Err(error) = &records {
                Some(format!("Could not read Council records: {error}"))
            } else if records
                .as_ref()
                .is_ok_and(|(fixes, _)| fixes.contains(&actual))
            {
                Some("A Fix's worktree: it stays its Fix's".into())
            } else if records
                .as_ref()
                .is_ok_and(|(_, kept)| tree.branch.as_ref().is_some_and(|b| kept.contains(b)))
            {
                Some("A Council run's worktree".into())
            } else if let Some(owner) = owned
                .get(&actual)
                .or_else(|| registration.as_ref().and_then(|r| owned.get(r)))
            {
                Some(format!("Owned by {owner}"))
            } else if !present(&actual) || tree.prunable.is_some() {
                Some("Its folder is gone".into())
            } else if !valid {
                Some("Its checkout does not match Git's registration".into())
            } else if tree.locked.is_some() {
                Some("Locked".into())
            } else if tree.branch.is_none() {
                Some("Detached HEAD".into())
            } else {
                None
            };
            let changes = if selected.is_none() && valid {
                crate::git::status::status(&env, &tree.path)
                    .ok()
                    .map(|s| s.changes.len())
            } else {
                None
            };
            rows.push(Candidate {
                repo: path.clone(),
                name: name.clone(),
                path: actual.to_string_lossy().into_owned(),
                branch: tree.branch,
                refusal,
                changes,
                outside_root: !actual.starts_with(&managed),
                head: tree.head,
                registration,
            });
        }
    }
    Ok(rows)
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

fn name(value: &str) -> Result<String> {
    let value = value.trim();
    if value.is_empty()
        || value.eq_ignore_ascii_case("Main checkouts")
        || value.chars().any(char::is_control)
    {
        return Err(Error::Other(
            "Enter a session name other than Main checkouts".into(),
        ));
    }
    Ok(value.into())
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
        created: crate::council::record::now(),
    };
    let parent = root(core).join(workspace).join("sessions");
    fs::create_dir_all(&parent)?;
    let dir = parent.join(&set.id);
    fs::create_dir(&dir)?;
    crate::store::atomic(&dir.join(MANIFEST), &serde_json::to_vec_pretty(&set)?)?;
    Ok(set)
}

pub fn rename(core: &AppState, workspace: &str, id: &str, label: &str) -> Result<()> {
    retitle(core, workspace, id, label, false).map(drop)
}

/// The agent's naming: only while the session still has the default name.
pub fn name_mission(core: &AppState, workspace: &str, id: &str, label: &str) -> Result<String> {
    retitle(core, workspace, id, label, true)
}

fn retitle(
    core: &AppState,
    workspace: &str,
    id: &str,
    label: &str,
    mission: bool,
) -> Result<String> {
    let name = name(label)?;
    if !segment(id) || id == MAIN {
        return Err(Error::Other("Choose a named session to rename".into()));
    }
    let _lock = lock(core)?;
    require_workspace(core, workspace)?;
    let path = root(core)
        .join(workspace)
        .join("sessions")
        .join(id)
        .join(MANIFEST);
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    if value.get("id").and_then(serde_json::Value::as_str) != Some(id) {
        return Err(Error::Other(format!("Invalid session {id}")));
    }
    if mission && value["name"] != NEW_MISSION {
        return Err(Error::Other(
            "The owner named this session; keep its name.".into(),
        ));
    }
    value["name"] = name.clone().into();
    crate::store::atomic(&path, &serde_json::to_vec_pretty(&value)?)?;
    Ok(name)
}

pub mod acceptance;
mod delete;
pub mod finish;
pub mod mission;
mod overlap;
pub mod plan_loop;
mod provision;
pub mod tasks;
pub use delete::{Plan, Row, Tree, delete_checkouts, delete_preview, delete_record, older_than};
pub use overlap::{Overlap, overlaps};
pub use provision::*;

#[cfg(test)]
mod tests;
