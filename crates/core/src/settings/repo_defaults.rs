//! Workspace defaults for repositories and per-repository exceptions.

mod edit;
#[cfg(test)]
mod tests;
mod upgrade;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::council::marks::{self, Council, Mark};
use crate::error::{Error, Result};
use crate::git::{discovery, pull};
use crate::processes::{Agents, Definition, Entry, gate};
use crate::secrets::Profiles;
use crate::sessions::tasks::Goes;
use crate::settings::{Settings, Workspace};
use crate::skills;
use crate::state::AppState;
use crate::store::{Item, Kind, RepoStore, Scope};

pub(crate) use crate::knowledge::norm;
pub use edit::{edit_default, edit_exception};
pub(crate) use edit::{no_check, own_check};
pub(crate) use upgrade::upgrade;

pub const BLOCK: &str = "repoDefaults";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Origin {
    Default,
    Own,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resolved<T> {
    pub value: T,
    pub origin: Origin,
}

impl<T> Resolved<T> {
    pub fn is_own(&self) -> bool {
        self.origin == Origin::Own
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(from = "SavedCheck", into = "SavedCheck")]
pub struct CheckSpec {
    pub command: String,
    pub folder: String,
    pub profile: Option<String>,
    pub agents: Agents,
}

/// A check as Settings have it: without `closed`, "off" is what nobody chose up to 0.11.3.
#[derive(Default, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct SavedCheck {
    command: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    folder: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    agents: Agents,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    closed: bool,
}

impl From<SavedCheck> for CheckSpec {
    fn from(saved: SavedCheck) -> Self {
        let unset = saved.agents == Agents::Closed && !saved.closed;
        Self {
            command: saved.command,
            folder: saved.folder,
            profile: saved.profile,
            agents: if unset {
                Agents::default()
            } else {
                saved.agents
            },
        }
    }
}

impl From<CheckSpec> for SavedCheck {
    fn from(spec: CheckSpec) -> Self {
        Self {
            command: spec.command,
            folder: spec.folder,
            profile: spec.profile,
            agents: spec.agents,
            closed: spec.agents == Agents::Closed,
        }
    }
}

impl CheckSpec {
    pub fn from_def(def: &Definition) -> Self {
        Self {
            command: def.command.clone(),
            folder: def.folder.clone(),
            profile: def.profile.clone(),
            agents: def.agents,
        }
    }

    pub fn to_def(&self) -> Definition {
        Definition {
            name: gate::NAME.into(),
            command: self.command.clone(),
            folder: self.folder.clone(),
            profile: self.profile.clone(),
            ready: None,
            agents: self.agents,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum CheckException {
    None,
    Set(CheckSpec),
}

impl From<CheckException> for Option<CheckSpec> {
    fn from(own: CheckException) -> Self {
        match own {
            CheckException::None => None,
            CheckException::Set(spec) => Some(spec),
        }
    }
}

impl From<Option<CheckSpec>> for CheckException {
    fn from(check: Option<CheckSpec>) -> Self {
        check.map_or(Self::None, Self::Set)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct TrustSetting {
    pub trusted: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub forks: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
}

impl TrustSetting {
    pub fn normalized(self) -> Self {
        let remote = (self.remote)
            .map(|r| r.trim().to_owned())
            .filter(|r| !r.is_empty() && r != "origin");
        Self { remote, ..self }
    }

    fn with(mut self, part: TrustPart) -> Self {
        match part {
            TrustPart::Trusted(on) => self.trusted = on,
            TrustPart::Forks(on) => self.forks = on,
            TrustPart::Remote(remote) => self.remote = remote,
        }
        self
    }

    pub fn from_mark(mark: &Mark) -> Self {
        Self {
            trusted: true,
            forks: mark.forks,
            remote: mark.remote.clone(),
        }
    }

    pub fn to_mark(&self, name: String) -> Mark {
        Mark {
            name,
            remote: self.remote.clone(),
            forks: self.forks,
            other: BTreeMap::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct SkillsSetting {
    pub agents: bool,
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled: BTreeSet<String>,
}

impl Default for SkillsSetting {
    fn default() -> Self {
        Self {
            agents: true,
            disabled: BTreeSet::new(),
        }
    }
}

impl From<skills::Config> for SkillsSetting {
    fn from(c: skills::Config) -> Self {
        Self {
            agents: c.agents,
            disabled: c.disabled,
        }
    }
}

impl From<SkillsSetting> for skills::Config {
    fn from(s: SkillsSetting) -> Self {
        Self {
            agents: s.agents,
            disabled: s.disabled,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Defaults {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_goes: Option<Goes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckSpec>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<TrustSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<SkillsSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environments: Option<Profiles>,
}

impl Defaults {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RepoException {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fetch: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work_goes: Option<Goes>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check: Option<CheckException>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trust: Option<TrustSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skills: Option<SkillsSetting>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub environments: Option<Profiles>,
    /// Takes no environments of its workspace.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alone: bool,
}

impl RepoException {
    fn is_alone(&self) -> bool {
        // 0.11.3 kept an empty list for it.
        self.alone || self.environments.as_ref().is_some_and(BTreeMap::is_empty)
    }

    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct WorkspaceDefaults {
    #[serde(default, skip_serializing_if = "Defaults::is_empty")]
    pub defaults: Defaults,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub exceptions: BTreeMap<String, RepoException>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Block {
    /// The values that earlier versions kept for each repository are shared out.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub upgraded: bool,
    /// Repositories whose store may still repeat a check or values that moved here.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub workspaces: BTreeMap<String, WorkspaceDefaults>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DefaultsResolved {
    pub fetch: bool,
    pub work_goes: Goes,
    pub check: Option<CheckSpec>,
    pub trust: TrustSetting,
    pub skills: SkillsSetting,
    pub environments: Profiles,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Effective {
    pub fetch: Resolved<bool>,
    pub work_goes: Resolved<Goes>,
    pub check: Resolved<Option<CheckSpec>>,
    pub trust: Resolved<TrustSetting>,
    pub skills: Resolved<SkillsSetting>,
    pub environments: Resolved<Profiles>,
}

impl Effective {
    pub fn has_own(&self) -> bool {
        self.fetch.is_own()
            || self.work_goes.is_own()
            || self.check.is_own()
            || self.trust.is_own()
            || self.skills.is_own()
            || self.environments.is_own()
    }

    pub fn summary(&self) -> Option<String> {
        let mut parts = Vec::new();
        if self.check.is_own() {
            parts.push(match &self.check.value {
                Some(spec) => format!("check: {}", spec.command),
                None => "no check".into(),
            });
        }
        if self.fetch.is_own() {
            parts.push(
                if self.fetch.value {
                    "fetch on"
                } else {
                    "fetch off"
                }
                .into(),
            );
        }
        if self.work_goes.is_own() {
            parts.push(
                match self.work_goes.value {
                    Goes::Main => "finished work to main",
                    Goes::MergeRequest => "finished work to merge request",
                }
                .into(),
            );
        }
        if self.trust.is_own() {
            let remote = self
                .trust
                .value
                .remote
                .as_deref()
                .filter(|r| !r.is_empty() && *r != "origin");
            parts.push(
                match (self.trust.value.trusted, self.trust.value.forks, remote) {
                    (true, true, Some(r)) => format!("agents may work here ({r}, with forks)"),
                    (true, false, Some(r)) => format!("agents may work here ({r})"),
                    (true, true, None) => "agents may work here (with forks)".into(),
                    (true, false, None) => "agents may work here".into(),
                    (false, _, _) => "agents may not work here".into(),
                },
            );
        }
        if self.skills.is_own() {
            parts.push(if !self.skills.value.agents {
                "skills: ~/.agents off".into()
            } else if !self.skills.value.disabled.is_empty() {
                format!("skills: {} off", self.skills.value.disabled.len())
            } else {
                "skills: own".into()
            });
        }
        if self.environments.is_own() {
            if self.environments.value.is_empty() {
                parts.push("no environments".into());
            } else {
                let names: Vec<_> = self.environments.value.keys().cloned().collect();
                parts.push(format!("environments: {}", names.join(", ")));
            }
        }
        if parts.is_empty() {
            return None;
        }
        if let Some(first) = parts.first_mut() {
            let mut chars = first.chars();
            if let Some(c) = chars.next() {
                *first = c.to_uppercase().chain(chars).collect();
            }
        }
        Some(parts.join(", "))
    }
}

/// One thing of a `TrustSetting`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrustPart {
    Trusted(bool),
    Forks(bool),
    Remote(Option<String>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DefaultEdit {
    Fetch(bool),
    WorkGoes(Goes),
    Check(Option<CheckSpec>),
    Trust(TrustSetting),
    TrustPart(TrustPart),
    SkillsAgents(bool),
    SkillsToggle { key: String, on: bool },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum ExceptionEdit {
    Fetch(Option<bool>),
    WorkGoes(Option<Goes>),
    Check(Option<CheckException>),
    Trust(Option<TrustSetting>),
    TrustPart(TrustPart),
    SkillsDefault,
    SkillsAgents(bool),
    SkillsToggle { key: String, on: bool },
    EnvironmentsOff,
    EnvironmentsDefault,
    ResetAll,
}

/// A path as one looks at it from a workspace; without one, from the first that has it.
#[derive(Clone, Copy)]
pub struct At<'a> {
    pub workspace: Option<&'a str>,
    pub path: &'a Path,
}

impl<'a, P: AsRef<Path> + ?Sized> From<&'a P> for At<'a> {
    fn from(path: &'a P) -> Self {
        Self {
            workspace: None,
            path: path.as_ref(),
        }
    }
}

impl<'a, P: AsRef<Path> + ?Sized> From<(&'a str, &'a P)> for At<'a> {
    fn from((workspace, path): (&'a str, &'a P)) -> Self {
        Self {
            workspace: Some(workspace),
            path: path.as_ref(),
        }
    }
}

/// The checkout that holds `path` and the main one of its repository, both real.
fn checkouts(path: &Path) -> (PathBuf, PathBuf) {
    let path = norm(path);
    let dir = path
        .ancestors()
        .find(|d| d.join(".git").exists())
        .unwrap_or(&path);
    let main = discovery::worktree_of(dir, &dir.join(".git"));
    let main = main.map_or_else(|| dir.to_owned(), |m| norm(Path::new(&m)));
    (dir.to_owned(), main)
}

/// The real path of the main checkout of the repository that `path` is in.
pub(crate) fn main_checkout(path: &Path) -> PathBuf {
    checkouts(path).1
}

/// The real path `at` as the workspace's list of repositories spells it.
fn listed(w: &Workspace, at: &Path) -> Option<String> {
    if crate::knowledge::excluded(w, at) {
        return None;
    }
    w.folders.iter().find_map(|f| {
        let f = Path::new(crate::any_path::trimmed(f));
        let rest = at.strip_prefix(norm(f)).ok()?;
        let at = match rest.as_os_str().is_empty() {
            true => f.to_owned(),
            false => f.join(rest),
        };
        Some(at.to_string_lossy().into_owned())
    })
}

/// Every workspace that holds the repository of `path`, with the repository's path in it.
pub fn places<'a>(
    settings: &'a Settings,
    path: &Path,
) -> impl Iterator<Item = (&'a Workspace, String)> + use<'a> {
    let (dir, main) = checkouts(path);
    settings.workspaces.iter().filter_map(move |w| {
        let repo = listed(w, &main).or_else(|| listed(w, &dir))?;
        Some((w, repo))
    })
}

pub(crate) fn place<'a>(settings: &Settings, at: impl Into<At<'a>>) -> Option<(String, String)> {
    let at = at.into();
    let mut found: Vec<_> = places(settings, at.path)
        .map(|(w, repo)| (w.id.clone(), repo))
        .collect();
    let mine = found.iter().position(|(ws, _)| at.workspace == Some(ws));
    (!found.is_empty()).then(|| found.swap_remove(mine.unwrap_or(0)))
}

/// `effective` for a caller that knows a path; None outside of every workspace.
pub(crate) fn effective_at<'a>(settings: &Settings, at: impl Into<At<'a>>) -> Option<Effective> {
    let (workspace, repo) = place(settings, at)?;
    Some(effective(settings, &workspace, &repo))
}

/// Whether `repo` takes no environments of `workspace`.
pub(crate) fn is_alone(settings: &Settings, workspace: &str, repo: &str) -> bool {
    let block: Block = settings.block(BLOCK).unwrap_or_default();
    let own = |w: &WorkspaceDefaults| w.exceptions.get(repo).is_some_and(RepoException::is_alone);
    block.workspaces.get(workspace).is_some_and(own)
}

/// Names the environments that `workspace` shares, or that `repo` has of its own there.
pub(crate) fn set_environments(
    settings: &mut Settings,
    workspace: &str,
    repo: Option<&str>,
    names: Profiles,
) {
    let mut block: Block = settings.block(BLOCK).unwrap_or_default();
    let ws = block.workspaces.entry(workspace.to_owned()).or_default();
    let names = (!names.is_empty()).then_some(names);
    if let Some(repo) = repo {
        let own = ws.exceptions.entry(repo.to_owned()).or_default();
        own.alone = own.is_alone();
        // An empty one says so to 0.11.3.
        own.environments = names.or_else(|| own.alone.then(Profiles::new));
        if own.is_empty() {
            ws.exceptions.remove(repo);
        }
    } else {
        ws.defaults.environments = names;
    }
    put(settings, &block);
}

fn workspace_trust(settings: &Settings, council: &Council, id: &str) -> Option<TrustSetting> {
    let w = settings.workspaces.iter().find(|w| w.id == id);
    let mark = council.workspace_mark(id, w.map_or("", |w| &w.name))?;
    Some(TrustSetting::from_mark(mark))
}

/// The settings of a workspace's repositories, read once to ask about many; it touches no file.
/// Values under the keys of earlier versions count as a repository's own.
pub struct Resolver {
    pub defaults: DefaultsResolved,
    exceptions: BTreeMap<String, RepoException>,
    fetch: BTreeMap<String, bool>,
    goes: BTreeMap<String, Goes>,
    council: Council,
}

impl Resolver {
    pub fn new(settings: &Settings, workspace: &str) -> Self {
        let mut block: Block = settings.block(BLOCK).unwrap_or_default();
        let WorkspaceDefaults {
            defaults: d,
            exceptions,
        } = block.workspaces.remove(workspace).unwrap_or_default();
        let council: Council = settings.block(marks::BLOCK).unwrap_or_default();
        let skills = || settings.block::<skills::Config>(skills::BLOCK);
        Self {
            defaults: DefaultsResolved {
                fetch: d.fetch.unwrap_or(pull::auto_fetch_seconds(settings) > 0),
                work_goes: d.work_goes.unwrap_or_default(),
                check: d.check,
                trust: workspace_trust(settings, &council, workspace)
                    .or(d.trust)
                    .unwrap_or_default()
                    .normalized(),
                skills: (d.skills).unwrap_or_else(|| skills().unwrap_or_default().into()),
                environments: d.environments.unwrap_or_default(),
            },
            exceptions,
            fetch: pull::own(settings),
            goes: settings.block(Goes::BLOCK).unwrap_or_default(),
            council,
        }
    }

    pub fn of(&self, repo: &str) -> Effective {
        let own = self.exceptions.get(repo).cloned().unwrap_or_default();
        let envs = (own.environments.clone()).or_else(|| own.alone.then(Profiles::new));
        let base = self.defaults.clone();
        let mark = self.council.repos.iter().find(|m| m.name == repo);
        Effective {
            fetch: resolve(self.fetch.get(repo).copied().or(own.fetch), base.fetch),
            work_goes: resolve(
                self.goes.get(repo).copied().or(own.work_goes),
                base.work_goes,
            ),
            check: resolve(own.check.map(Option::from), base.check),
            trust: resolve(
                (mark.map(TrustSetting::from_mark).or(own.trust)).map(TrustSetting::normalized),
                base.trust,
            ),
            skills: resolve(own.skills, base.skills),
            environments: resolve(envs, base.environments),
        }
    }
}

pub fn defaults_of(settings: &Settings, workspace: &str) -> DefaultsResolved {
    Resolver::new(settings, workspace).defaults
}

fn resolve<T>(own: Option<T>, default: T) -> Resolved<T> {
    let origin = match own {
        Some(_) => Origin::Own,
        None => Origin::Default,
    };
    Resolved {
        value: own.unwrap_or(default),
        origin,
    }
}

/// The value in force for each setting of `repo`, as its workspace lists it, and its origin. A
/// check in the repository's store goes before the one here.
pub fn effective(settings: &Settings, workspace: &str, repo: &str) -> Effective {
    Resolver::new(settings, workspace).of(repo)
}

pub(crate) fn any_fetch_on(settings: &Settings) -> bool {
    let block: Block = settings.block(BLOCK).unwrap_or_default();
    block.workspaces.values().any(|w| {
        w.defaults.fetch == Some(true) || w.exceptions.values().any(|e| e.fetch == Some(true))
    })
}

pub(crate) fn skills_for(
    core: &AppState,
    workspace: Option<&str>,
    repo: Option<&str>,
) -> skills::Config {
    let settings = &core.get_settings();
    let own = repo.and_then(|repo| {
        places(settings, Path::new(repo))
            .find(|(w, _)| workspace.is_none_or(|id| id == w.id))
            .map(|(w, repo)| effective(settings, &w.id, &repo).skills.value)
    });
    own.unwrap_or_else(|| defaults_of(settings, workspace.unwrap_or_default()).skills)
        .into()
}

/// The checks in `repo`'s store, the one that wins first.
fn stored_checks(core: &AppState, repo: &Path) -> Result<Vec<Item>> {
    let mut items = vec![];
    for entry in RepoStore::open(core, repo)?.list(core, Kind::Processes)? {
        match entry {
            Ok(item) if item.name == gate::FILE => items.push(item),
            Err(fault) if fault.name == gate::FILE => return Err(Error::Other(fault.reason)),
            _ => {}
        }
    }
    Ok(items)
}

/// `found` and the check of the settings when the store has none.
pub(crate) fn with_check(core: &AppState, repo: At, mut found: Vec<Entry>) -> Vec<Entry> {
    if !found.iter().any(|e| e.name == gate::NAME) {
        found.extend(check_entry(core, repo));
    }
    found
}

fn check_entry(core: &AppState, repo: At) -> Option<Entry> {
    let spec = effective_at(&core.get_settings(), repo)?.check.value?;
    Some(Entry {
        name: gate::NAME.into(),
        item: Item {
            kind: Kind::Processes,
            name: gate::FILE.into(),
            scope: Scope::Local,
            path: PathBuf::new(),
            hash: String::new(),
            trusted: true,
            overridden: false,
        },
        def: Ok(spec.to_def()),
    })
}

/// The mark that trusts `repo` as a whole, with its words. A workspace trusts what is in its
/// folders, not a worktree elsewhere.
pub(crate) fn trust_for(core: &AppState, p: &Council, repo: &str) -> Option<(Mark, String)> {
    let path = norm(Path::new(repo));
    let mark = (p.repos.iter().find(|m| m.name == repo))
        .or_else(|| p.repos.iter().find(|m| norm(Path::new(&m.name)) == path));
    if let Some(mark) = mark {
        return Some((mark.clone(), "allowed in this repository".into()));
    }
    let settings = core.get_settings();
    let found: Vec<_> = places(&settings, &path)
        .filter(|(w, _)| listed(w, &path).is_some())
        .map(|(w, repo)| {
            let mut trust = effective(&settings, &w.id, &repo).trust;
            if !trust.is_own()
                && let Some(marked) = workspace_trust(&settings, p, &w.id)
            {
                trust.value = marked;
            }
            (w, trust)
        })
        .collect();
    let own = found.iter().find(|(_, t)| t.is_own());
    if let Some((_, own)) = own {
        let mark = own.value.to_mark(repo.into());
        return own
            .value
            .trusted
            .then(|| (mark, "allowed in this repository".into()));
    }
    let (w, trust) = found.iter().find(|(_, t)| t.value.trusted)?;
    let why = format!("allowed in the workspace {}", w.name);
    Some((trust.value.to_mark(w.id.clone()), why))
}

pub(crate) fn require_workspace(settings: &Settings, id: &str) -> Result<()> {
    match settings.workspaces.iter().any(|w| w.id == id) {
        true => Ok(()),
        false => Err(Error::Other("Add a folder with repositories first.".into())),
    }
}

pub(crate) fn prune_workspace(settings: &mut Settings, workspace: &str) {
    if let Some(mut block) = settings.block::<Block>(BLOCK)
        && block.workspaces.remove(workspace).is_some()
    {
        put(settings, &block);
    }
}

pub(crate) fn copy_repo(settings: &mut Settings, workspace: &str, from: &str, to: &str) {
    let turn_off = |all: &mut BTreeSet<String>| {
        let (from, to) = (norm(Path::new(from)), main_checkout(Path::new(to)));
        all.extend(skills::keys_at(all, &from, &to));
    };
    if let Some(mut config) = settings.block::<skills::Config>(skills::BLOCK) {
        turn_off(&mut config.disabled);
        if let Ok(config) = serde_json::to_value(config) {
            settings.other.insert(skills::BLOCK.into(), config);
        }
    }
    if let Some(mut block) = settings.block::<Block>(BLOCK)
        && let Some(ws) = block.workspaces.get_mut(workspace)
    {
        super::copy(&mut ws.exceptions, from, to);
        let own = ws.exceptions.get_mut(to).and_then(|e| e.skills.as_mut());
        for skills in own.into_iter().chain(&mut ws.defaults.skills) {
            turn_off(&mut skills.disabled);
        }
        put(settings, &block);
    }
}

fn put(settings: &mut Settings, block: &Block) {
    if let Ok(block) = serde_json::to_value(block) {
        settings.other.insert(BLOCK.into(), block);
    }
}
