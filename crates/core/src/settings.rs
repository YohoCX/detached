use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use serde::de::{DeserializeOwned, IgnoredAny};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::env::Env;
use crate::error::{Error, Result};
use crate::git::{discovery, worktree};
use crate::knowledge::norm;
use crate::sessions::finish::HISTORY;
use crate::state::AppState;
use crate::types::{EnvInfo, RepoInfo};

mod kept;
mod keymap;
pub use kept::kept;
use kept::{copy, put};
pub mod remote_nat;
pub mod repo_defaults;
mod upgrade;
mod work_limit;
pub use keymap::{Keymap, TerminalKeys};
pub use upgrade::MOVED;
pub(crate) use upgrade::{move_chords, upgrade};
pub use work_limit::WorkLimit;

/// `settings.json`. `AppState::update` is its one writer; a save anywhere else does not compile:
///
/// ```compile_fail
/// let dir = std::env::temp_dir();
/// detached_core::settings::Settings::default().save(&dir).unwrap();
/// ```
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    pub workspaces: Vec<Workspace>,
    /// Repo path -> account id.
    pub repo_accounts: BTreeMap<String, String>,
    /// Repo path -> host -> account id, for forge API calls.
    pub forge_accounts: BTreeMap<String, BTreeMap<String, String>>,
    /// Repo path -> the remote whose project has the MRs.
    pub mr_remotes: BTreeMap<String, String>,
    pub git_path: Option<String>,
    /// Main file suffix -> suffixes of the files nested under it, over the UI's defaults.
    pub file_nesting: BTreeMap<String, Vec<String>>,
    /// Top-level keys this build does not know: modules' blocks, kept as they are.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
    #[doc(hidden)]
    #[serde(skip)]
    pub recovery: Recovery,
}

/// Named folders, the window's context: the window shows one workspace's repos at a time.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Workspace {
    /// Made once; what chats, tabs and ui_state keys name.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    pub name: String,
    pub folders: Vec<String>,
    pub excluded_repos: Vec<String>,
    /// Unused since one workspace shows at a time; kept so an older build still lists repos.
    pub active: bool,
    /// Fields a later build added, kept as they are.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

fn new_id() -> String {
    crate::backend::random()[..8].into()
}

impl Workspace {
    fn new(name: String) -> Workspace {
        Workspace {
            id: new_id(),
            name,
            active: true,
            ..Default::default()
        }
    }

    fn exclude(&mut self, path: String) {
        if !self.excluded_repos.contains(&path) {
            self.excluded_repos.push(path);
        }
    }
}

const FILE: &str = "settings.json";
const APPEARANCE: &str = "appearance";
pub const DEFAULT_TEXT_SIZE: i32 = 100;
pub const MIN_TEXT_SIZE: i32 = 80;
pub const MAX_TEXT_SIZE: i32 = 200;
pub const TEXT_SIZE_STEP: i32 = 10;

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Appearance {
    text_size: Option<i64>,
}

fn text_size_percent(percent: i64) -> i32 {
    let percent = percent.clamp(MIN_TEXT_SIZE.into(), MAX_TEXT_SIZE.into()) as i32;
    (percent + TEXT_SIZE_STEP / 2) / TEXT_SIZE_STEP * TEXT_SIZE_STEP
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Recovery {
    invalid: BTreeMap<String, Value>,
    file: Option<FileProblem>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct FileProblem {
    pub file: PathBuf,
    pub backup: Option<PathBuf>,
    pub error: String,
}

pub fn read_json<T: DeserializeOwned>(
    file: &Path,
    move_aside: bool,
) -> std::result::Result<Option<T>, FileProblem> {
    let (error, backup) = match std::fs::read(file) {
        Ok(bytes) => match serde_json::from_slice(&bytes) {
            Ok(value) => return Ok(Some(value)),
            Err(e) if move_aside => match backup_bad(file) {
                Ok(backup) => (e.to_string(), Some(backup)),
                Err(backup) => (
                    format!("{e}. Could not move the file aside: {backup}"),
                    None,
                ),
            },
            Err(e) => (e.to_string(), None),
        },
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => (e.to_string(), None),
    };
    Err(FileProblem {
        file: file.into(),
        backup,
        error,
    })
}

/// Moves aside the app's files that hold no JSON, as a power cut leaves them, so that their stores begin anew.
pub fn set_aside_broken(core: &AppState) -> Vec<FileProblem> {
    let inside = |dir: &Path| {
        let entries = std::fs::read_dir(dir).into_iter().flatten().flatten();
        entries.map(|entry| entry.path())
    };
    let histories = inside(&core.data_dir.join("workspaces")).map(|dir| dir.join(HISTORY));
    inside(&core.data_dir)
        .filter(|file| file.extension().is_some_and(|ext| ext == "json"))
        .chain(histories)
        .chain([core.config_dir.join(crate::trust::FILE)])
        .filter_map(|file| read_json::<IgnoredAny>(&file, true).err())
        .filter(|problem| problem.backup.is_some())
        .collect()
}

fn backup_bad(file: &Path) -> std::io::Result<PathBuf> {
    for i in 0.. {
        let backup = file.with_added_extension(if i == 0 {
            "bad".into()
        } else {
            format!("bad.{i}")
        });
        // Creating the link fails if the backup name already exists.
        match std::fs::hard_link(file, &backup) {
            Ok(()) => {
                std::fs::remove_file(file)?;
                return Ok(backup);
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    unreachable!()
}

impl Settings {
    pub fn text_size(&self) -> i32 {
        self.block::<Appearance>(APPEARANCE)
            .and_then(|block| block.text_size)
            .map_or(DEFAULT_TEXT_SIZE, text_size_percent)
    }

    pub fn load(dir: &Path) -> Settings {
        Self::load_or(dir, Self::default)
    }

    fn load_or(dir: &Path, fallback: impl FnOnce() -> Settings) -> Settings {
        let mut raw: BTreeMap<String, Value> = match read_json(&dir.join(FILE), true) {
            Ok(Some(raw)) => raw,
            Ok(None) => return fallback(),
            Err(problem) => {
                let mut settings = fallback();
                settings.recovery.file = Some(problem);
                return settings;
            }
        };
        let mut settings = Settings::default();
        macro_rules! field {
            ($name:literal, $field:ident) => {
                if let Some(value) = raw.remove($name) {
                    match Deserialize::deserialize(&value) {
                        Ok(parsed) => settings.$field = parsed,
                        Err(_) => {
                            settings.recovery.invalid.insert($name.into(), value);
                        }
                    }
                }
            };
        }
        field!("workspaces", workspaces);
        field!("repoAccounts", repo_accounts);
        field!("forgeAccounts", forge_accounts);
        field!("mrRemotes", mr_remotes);
        field!("gitPath", git_path);
        field!("fileNesting", file_nesting);
        settings.other = raw;
        settings
    }

    pub fn file_problem(&self) -> Option<&FileProblem> {
        self.recovery.file.as_ref()
    }

    pub fn invalid_blocks(&self) -> Vec<&str> {
        use crate::sessions::tasks::Goes;
        use crate::{adapters, chat_settings, council::marks, git::files, secrets, skills};
        let mut names: Vec<_> = self.recovery.invalid.keys().map(String::as_str).collect();
        macro_rules! check {
            ($name:expr, $ty:ty) => {
                if self.invalid::<$ty>($name) {
                    names.push($name);
                }
            };
        }
        check!(APPEARANCE, Appearance);
        check!(adapters::BLOCK, adapters::Config);
        check!(crate::asks::BLOCK, crate::asks::Rules);
        check!(chat_settings::BLOCK, chat_settings::Preset);
        check!(marks::BLOCK, marks::Council);
        check!("panels", marks::Council);
        check!("files", files::TreeSettings);
        check!(crate::forge::BLOCK, crate::forge::Settings);
        check!(crate::git::pull::BLOCK, crate::git::pull::Config);
        check!(crate::os::KeepAwake::BLOCK, crate::os::KeepAwake);
        check!(secrets::BLOCK, BTreeMap<String, Vec<String>>);
        check!(skills::BLOCK, skills::Config);
        check!(crate::store::TRUST, BTreeMap<String, String>);
        check!(crate::plugins::BLOCK, crate::plugins::Block);
        check!(crate::knowledge::BLOCK, crate::knowledge::Map);
        check!(crate::jira::BLOCK, crate::jira::Config);
        check!(Goes::BLOCK, BTreeMap<String, Goes>);
        check!(crate::usage::BLOCK, crate::usage::Pricing);
        check!(remote_nat::BLOCK, remote_nat::NatMappings);
        check!(repo_defaults::BLOCK, repo_defaults::Block);
        names
    }

    /// Whether a saved block under `name` cannot be read as `T`.
    pub fn invalid<T: DeserializeOwned>(&self, name: &str) -> bool {
        self.other.contains_key(name) && self.block::<T>(name).is_none()
    }

    /// The block a module keeps under its own top-level key; None when absent or not a `T`.
    pub fn block<T: DeserializeOwned>(&self, name: &str) -> Option<T> {
        T::deserialize(self.other.get(name)?).ok()
    }

    fn save(&self, dir: &Path) -> Result<()> {
        if let Some(problem) = self.file_problem().filter(|p| p.backup.is_none()) {
            return Err(Error::Other(format!(
                "Cannot save settings.json: {}",
                problem.error
            )));
        }
        let bytes = if self.recovery.invalid.is_empty() {
            serde_json::to_vec_pretty(self)?
        } else {
            let mut value = serde_json::to_value(self)?;
            if let Value::Object(fields) = &mut value {
                fields.extend(self.recovery.invalid.clone());
            }
            serde_json::to_vec_pretty(&value)?
        };
        std::fs::create_dir_all(dir)?;
        crate::store::atomic(&dir.join(FILE), &bytes)
    }
}

impl AppState {
    pub fn change_text_size(&self, change: impl FnOnce(i32) -> i32) -> Result<Settings> {
        self.update(|s| {
            let percent = text_size_percent(change(s.text_size()).into());
            let mut appearance = s
                .block::<serde_json::Map<String, Value>>(APPEARANCE)
                .unwrap_or_default();
            appearance.insert("textSize".into(), percent.into());
            s.other.insert(APPEARANCE.into(), appearance.into());
            Ok(())
        })
    }

    pub fn get_settings(&self) -> Settings {
        self.settings.lock().unwrap().clone()
    }

    /// Re-reads `settings.json` from disk, e.g. after a broken file or block was fixed.
    pub fn reload_settings(&self) {
        let next = Settings::load(&self.config_dir);
        *self.settings.lock().unwrap() = next;
        self.settings_changed();
    }

    /// Memory keeps the old settings when the save fails.
    pub(crate) fn update(&self, f: impl FnOnce(&mut Settings) -> Result<()>) -> Result<Settings> {
        lock(self)?.update(f)
    }

    fn update_locked(
        guard: &Lock<'_>,
        f: impl FnOnce(&mut Settings) -> Result<()>,
        saved: impl FnOnce(),
    ) -> Result<Settings> {
        let core = guard.core;
        // Who only reads the settings does not wait for the disk.
        let mut next = Settings::load_or(&core.config_dir, || core.get_settings());
        f(&mut next)?;
        next.save(&core.config_dir)?;
        *core.settings.lock().unwrap() = next.clone();
        saved();
        core.settings_changed();
        Ok(next)
    }

    pub(crate) fn settings_changed(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    /// Moves `file`, which nobody can open again, to `.bad` and tells of it.
    pub(crate) fn set_aside(&self, file: &Path, error: String) -> Result<()> {
        let backup = Some(backup_bad(file)?);
        self.set_aside.lock().unwrap().push(FileProblem {
            file: file.into(),
            backup,
            error,
        });
        self.settings_changed();
        Ok(())
    }

    /// What was set aside since this was last asked.
    pub fn take_set_aside(&self) -> Vec<FileProblem> {
        std::mem::take(&mut self.set_aside.lock().unwrap())
    }

    /// Bumped by each saved change.
    pub fn revision(&self) -> u64 {
        self.revision.load(Ordering::SeqCst)
    }

    /// Writes a module's block; a key this build knows is not one.
    pub fn set_block(&self, name: &str, value: impl Serialize) -> Result<Settings> {
        check_block_name(name)?;
        let value = serde_json::to_value(value)?;
        self.update(|s| {
            s.other.insert(name.into(), value);
            Ok(())
        })
    }

    pub fn change_block<T: Default + DeserializeOwned + Serialize>(
        &self,
        name: &str,
        edit: impl FnOnce(&mut T),
    ) -> Result<Settings> {
        lock(self)?.change_block(name, edit)
    }

    pub(crate) fn edit_block(
        &self,
        name: &str,
        edit: impl FnOnce(Option<&Value>) -> Result<Value>,
    ) -> Result<Settings> {
        lock(self)?.edit_block(name, edit)
    }

    fn update_field(&self, name: &str, edit: impl FnOnce(&mut Settings)) -> Result<Settings> {
        self.update(|s| {
            s.recovery.invalid.remove(name);
            edit(s);
            Ok(())
        })
    }

    pub(crate) fn saved_workspaces(&self) -> Result<Vec<Workspace>> {
        let file = self.config_dir.join(FILE);
        let raw = read_json::<BTreeMap<String, Value>>(&file, false)
            .map_err(|problem| Error::Other(problem.error))?;
        raw.and_then(|mut raw| raw.remove("workspaces"))
            .map(serde_json::from_value)
            .transpose()
            .map(|workspaces| workspaces.unwrap_or_default())
            .map_err(Into::into)
    }

    /// The repos of workspace `id`; none when there is no such workspace.
    pub fn list_repos(&self, id: &str) -> Vec<RepoInfo> {
        self.list_repos_with_linked(id).0
    }

    /// The repos of workspace `id` together with the linked worktrees discovered per main repo.
    pub fn list_repos_with_linked(
        &self,
        id: &str,
    ) -> (Vec<RepoInfo>, HashMap<PathBuf, Vec<worktree::Linked>>) {
        let s = self.get_settings();
        s.workspaces
            .iter()
            .find(|w| w.id == id)
            .map_or_else(|| (vec![], HashMap::new()), |w| self.repos_with_linked(w))
    }

    /// Every workspace's repos; one in several of them is listed once.
    pub fn all_repos(&self) -> Vec<RepoInfo> {
        let mut seen = HashSet::new();
        let s = self.get_settings();
        let all = s.workspaces.iter().flat_map(|w| self.repos_of(w));
        let mut all: Vec<_> = all.filter(|r| seen.insert(r.path.clone())).collect();
        discovery::tell_apart(&mut all);
        all
    }

    pub(crate) fn repos_of(&self, w: &Workspace) -> Vec<RepoInfo> {
        self.repos_with_linked(w).0
    }

    fn finalize_repos(&self, w: &Workspace, repos: &mut [RepoInfo]) {
        discovery::tell_apart(repos);
        let settings = self.get_settings();
        for repo in repos {
            repo.read_only = crate::knowledge::is_read_only_in(
                &settings,
                &w.id,
                Path::new(&repo.path),
                repo.worktree_of.as_deref(),
            );
        }
    }

    pub(crate) fn main_repos_of(&self, w: &Workspace) -> Vec<RepoInfo> {
        let mut repos = discovery::discover(&w.folders, &w.excluded_repos);
        self.finalize_repos(w, &mut repos);
        repos
    }

    pub(crate) fn repos_with_linked(
        &self,
        w: &Workspace,
    ) -> (Vec<RepoInfo>, HashMap<PathBuf, Vec<worktree::Linked>>) {
        let mut repos = discovery::discover(&w.folders, &w.excluded_repos);
        let linked = discovery::add_linked_trees(self, &mut repos, &w.excluded_repos);
        self.finalize_repos(w, &mut repos);
        (repos, linked)
    }

    /// Gives every workspace without an id one, in one save; none when all have one.
    pub fn assign_ids(&self) -> Result<()> {
        if self
            .get_settings()
            .workspaces
            .iter()
            .all(|w| !w.id.is_empty())
        {
            return Ok(());
        }
        self.update(|s| {
            for w in s.workspaces.iter_mut().filter(|w| w.id.is_empty()) {
                w.id = new_id();
            }
            Ok(())
        })
        .map(drop)
    }

    /// Changes workspace `id` and lists its repos again.
    fn in_workspace(&self, id: &str, f: impl FnOnce(&mut Workspace)) -> Result<Vec<RepoInfo>> {
        self.update(|s| {
            let w = s
                .workspaces
                .iter_mut()
                .find(|w| w.id == id)
                .ok_or_else(|| Error::Other(format!("No workspace {id}")))?;
            f(w);
            Ok(())
        })?;
        Ok(self.list_repos(id))
    }

    /// Adds to workspace `id`, by default the first one, made as Default when there is none, so a
    /// first folder needs no setup.
    pub fn add_folder(&self, id: Option<String>, path: String) -> Result<Vec<RepoInfo>> {
        self.add_folder_in(id, path, false).map(|(_, repos)| repos)
    }

    pub(crate) fn add_folder_in(
        &self,
        id: Option<String>,
        path: String,
        read_only: bool,
    ) -> Result<(String, Vec<RepoInfo>)> {
        let mut index = 0;
        let settings = self.update(|s| {
            if let Some(id) = id {
                index = s
                    .workspaces
                    .iter()
                    .position(|w| w.id == id)
                    .ok_or_else(|| Error::Other(format!("No workspace {id}")))?;
            } else if s.workspaces.is_empty() {
                s.workspaces.push(Workspace::new("Default".into()));
            }
            s.recovery.invalid.remove("workspaces");
            s.add_folder(index, path, read_only)
        })?;
        let w = &settings.workspaces[index];
        Ok((w.id.clone(), self.repos_of(w)))
    }

    pub fn remove_folder(&self, id: String, path: String) -> Result<Vec<RepoInfo>> {
        let trimmed = crate::any_path::trimmed(&path).to_owned();
        self.update(|s| {
            let w = s
                .workspaces
                .iter_mut()
                .find(|w| w.id == id)
                .ok_or_else(|| Error::Other(format!("No workspace {id}")))?;
            w.folders.retain(|f| crate::any_path::trimmed(f) != trimmed);
            w.excluded_repos.retain(|p| covers_folder(&w.folders, p));
            crate::knowledge::prune_folder(s, &id, &trimmed);
            Ok(())
        })?;
        Ok(self.list_repos(&id))
    }

    pub fn exclude_repo(&self, id: String, path: String) -> Result<Vec<RepoInfo>> {
        self.in_workspace(&id, |w| w.exclude(path))
    }

    pub fn include_repo(&self, id: String, path: String) -> Result<Vec<RepoInfo>> {
        let path = norm(Path::new(&path));
        self.in_workspace(&id, |w| {
            w.excluded_repos.retain(|p| norm(Path::new(p)) != path)
        })
    }

    /// Lists the repository at `to` in the place of the one at `from`, with what is set for it.
    pub fn relocate_repo(&self, id: String, from: String, to: String) -> Result<Vec<RepoInfo>> {
        let from = crate::any_path::trimmed(&from).to_owned();
        let to = crate::any_path::trimmed(&to).to_owned();
        let settings = lock(self)?;
        crate::secrets::copy_repo(self, &id, &from, &to)?;
        settings.update(|s| {
            let index = (s.workspaces.iter().position(|w| w.id == id))
                .ok_or_else(|| Error::Other(format!("No workspace {id}")))?;
            let read_only = crate::knowledge::is_read_only_in(s, &id, Path::new(&from), None);
            // The old path keeps its own, as another workspace may still have it.
            copy(&mut s.repo_accounts, &from, &to);
            copy(&mut s.forge_accounts, &from, &to);
            copy(&mut s.mr_remotes, &from, &to);
            repo_defaults::copy_repo(s, &id, &from, &to);
            s.add_folder(index, to, read_only)?;
            let w = &mut s.workspaces[index];
            let before = w.folders.len();
            w.folders.retain(|f| crate::any_path::trimmed(f) != from);
            let was_folder = w.folders.len() < before;
            let held_elsewhere = w
                .folders
                .iter()
                .any(|f| crate::any_path::inside(&from, f).is_some());
            if !was_folder || held_elsewhere {
                w.exclude(from.clone());
            }
            if was_folder {
                w.excluded_repos.retain(|p| covers_folder(&w.folders, p));
                crate::knowledge::prune_folder(s, &id, &from);
            }
            Ok(())
        })?;
        drop(settings);
        Ok(self.list_repos(&id))
    }

    /// A new empty workspace, or workspace `from` renamed when given: its id.
    pub fn save_workspace(&self, name: String, from: Option<String>) -> Result<String> {
        lock(self)?.save_workspace(name, from)
    }

    /// Drops workspace `id` from the settings; its folders and repos stay where they are.
    pub fn remove_workspace(&self, id: String) -> Result<()> {
        let folders = crate::sessions::workspace_folders(self, &id);
        crate::secrets::remove_workspace(self, &id)?;
        self.update_field("workspaces", |s| {
            s.workspaces.retain(|w| w.id != id);
            crate::knowledge::prune_workspace(s, &id);
            repo_defaults::prune_workspace(s, &id);
        })?;
        let _ = crate::chat_index::archive_workspace(self, &id, &folders);
        Ok(())
    }

    pub fn set_repo_account(&self, repo: String, account_id: Option<String>) -> Result<Settings> {
        self.update_field("repoAccounts", |s| {
            put(&mut s.repo_accounts, repo, account_id)
        })
    }

    pub fn set_forge_account(
        &self,
        repo: String,
        host: String,
        account_id: Option<String>,
    ) -> Result<Settings> {
        self.update_field("forgeAccounts", |s| {
            let own = kept::at(&s.forge_accounts, Path::new(&repo));
            let mut hosts = own.cloned().unwrap_or_default();
            match account_id {
                Some(id) => hosts.insert(host, id),
                None => hosts.remove(&host),
            };
            let hosts = Some(hosts).filter(|hosts| !hosts.is_empty());
            put(&mut s.forge_accounts, repo, hosts);
        })
    }

    pub fn set_mr_remote(&self, repo: String, remote: Option<String>) -> Result<Settings> {
        self.update_field("mrRemotes", |s| put(&mut s.mr_remotes, repo, remote))
    }

    pub fn set_git_path(&self, path: Option<String>) -> Result<EnvInfo> {
        let (env, _) = Env::detect(path.as_deref());
        let mut applied = None;
        Self::update_locked(
            &lock(self)?,
            |s| {
                s.recovery.invalid.remove("gitPath");
                s.git_path = path;
                Ok(())
            },
            || {
                applied = Some(self.replace_env(env));
            },
        )?;
        Ok(applied.unwrap_or_else(|| self.env()).info())
    }
}

pub(crate) struct Lock<'a> {
    pub(crate) core: &'a AppState,
    _file: std::fs::File,
}

pub(crate) fn lock(core: &AppState) -> Result<Lock<'_>> {
    let _file = crate::store::file_lock(&core.config_dir.join(".settings.lock"))?;
    Ok(Lock { core, _file })
}

impl Lock<'_> {
    fn edit_block(
        &self,
        name: &str,
        edit: impl FnOnce(Option<&Value>) -> Result<Value>,
    ) -> Result<Settings> {
        check_block_name(name)?;
        self.update(|s| {
            let block = edit(s.other.get(name))?;
            s.other.insert(name.into(), block);
            Ok(())
        })
    }

    pub(crate) fn change_block<T: Default + DeserializeOwned + Serialize>(
        &self,
        name: &str,
        edit: impl FnOnce(&mut T),
    ) -> Result<Settings> {
        self.edit_block(name, |raw| {
            let mut block = raw.and_then(|v| T::deserialize(v).ok()).unwrap_or_default();
            edit(&mut block);
            Ok(serde_json::to_value(block)?)
        })
    }

    pub(crate) fn save_workspace(&self, name: String, from: Option<String>) -> Result<String> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(Error::Other("A workspace needs a name".into()));
        }
        let mut id = from.clone().unwrap_or_default();
        self.update(|s| {
            if s.workspaces.iter().any(|w| w.name == name) {
                return Err(Error::Other(format!("Workspace {name} already exists")));
            }
            if let Some(from) = from {
                let w = s
                    .workspaces
                    .iter_mut()
                    .find(|w| w.id == from)
                    .ok_or_else(|| Error::Other(format!("No workspace {from}")))?;
                w.name = name;
            } else {
                let w = Workspace::new(name);
                id = w.id.clone();
                s.workspaces.push(w);
                s.recovery.invalid.remove("workspaces");
            }
            Ok(())
        })?;
        Ok(id)
    }

    pub(crate) fn update(&self, f: impl FnOnce(&mut Settings) -> Result<()>) -> Result<Settings> {
        AppState::update_locked(self, f, || {})
    }
}

fn covers_folder(folders: &[String], path: &str) -> bool {
    let target = norm(Path::new(path));
    folders.iter().any(|f| {
        crate::any_path::inside(path, f).is_some() || target.starts_with(norm(Path::new(f)))
    })
}

fn check_block_name(name: &str) -> Result<()> {
    if serde_json::to_value(Settings::default())?
        .get(name)
        .is_some()
    {
        return Err(Error::Other(format!("{name} is not a block")));
    }
    Ok(())
}

impl Settings {
    /// Adds the folder to the workspace; what was taken off the list in it is listed again.
    fn add_folder(&mut self, index: usize, path: String, read_only: bool) -> Result<()> {
        let path = crate::any_path::trimmed(&path).to_owned();
        let w = &mut self.workspaces[index];
        let added = norm(Path::new(&path));
        w.excluded_repos
            .retain(|p| !norm(Path::new(p)).starts_with(&added));
        if !w
            .folders
            .iter()
            .any(|f| crate::any_path::trimmed(f) == path)
        {
            w.folders.push(path.clone());
        }
        let id = w.id.clone();
        match read_only {
            true => crate::knowledge::mark(self, id, path),
            false => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests;
