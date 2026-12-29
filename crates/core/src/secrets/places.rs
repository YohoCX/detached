//! Where an environment is set: everywhere, for the repositories of a workspace or for one of
//! them. Settings keep the names, the store the values; a value that Settings do not name is none.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde::{Deserialize, Serialize};

use super::{BLOCK, FILE, Profiles, Values, read, read_to_change, write};
use crate::error::{Error, Result};
use crate::settings::Settings;
use crate::settings::repo_defaults::{self, At, Block};
use crate::state::AppState;
use crate::store::RepoStore;

/// Where a variable comes from, the nearest last.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum Level {
    Everywhere,
    Workspace,
    Repository,
    /// From the plugin that made the checkout.
    Checkout,
}

/// Each environment's variables with the nearest level that sets them.
pub type Environments = BTreeMap<String, BTreeMap<String, Level>>;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Place {
    Everywhere,
    Workspace(String),
    /// A repository as its workspace lists it.
    Repository(String, String),
}

fn workspace_keys(ws: &str) -> [String; 2] {
    ["ws", "own"].map(|level| format!("{level}:{}:{ws}:", ws.len()))
}

impl Place {
    /// The repository of `path` in `workspace`.
    pub fn repository(settings: &Settings, workspace: &str, path: &Path) -> Result<Self> {
        repo_defaults::place(settings, At::from((workspace, path)))
            .filter(|(ws, _)| ws == workspace)
            .map(|(ws, repo)| Self::Repository(ws, repo))
            .ok_or_else(|| Error::Other(format!("{} is not in this workspace.", path.display())))
    }

    pub fn level(&self) -> Level {
        match self {
            Self::Everywhere => Level::Everywhere,
            Self::Workspace(_) => Level::Workspace,
            Self::Repository(..) => Level::Repository,
        }
    }

    pub(super) fn key(&self, profile: &str) -> String {
        match self {
            Self::Everywhere => profile.into(),
            Self::Workspace(ws) => format!("{}{profile}", workspace_keys(ws)[0]),
            Self::Repository(ws, repo) => {
                format!("{}{}:{repo}:{profile}", workspace_keys(ws)[1], repo.len())
            }
        }
    }

    /// The environments set here, with their variables.
    pub fn names(&self, settings: &Settings) -> Profiles {
        let block = || settings.block::<Block>(repo_defaults::BLOCK);
        match self {
            Self::Everywhere => settings.block(BLOCK),
            Self::Workspace(ws) => block()
                .and_then(|mut b| b.workspaces.remove(ws))
                .and_then(|w| w.defaults.environments),
            Self::Repository(ws, repo) => block()
                .and_then(|mut b| b.workspaces.remove(ws)?.exceptions.remove(repo))
                .and_then(|own| own.environments),
        }
        .unwrap_or_default()
    }

    /// Why the environments saved at this place cannot be read; None when they are readable.
    pub fn unreadable(&self, settings: &Settings) -> Option<String> {
        if let Some(problem) = settings.file_problem().filter(|p| p.backup.is_none()) {
            return Some(format!("Could not read settings.json: {}", problem.error));
        }
        match self {
            Self::Everywhere if settings.invalid::<Profiles>(BLOCK) => {
                Some(format!("Could not read \"{BLOCK}\" in settings.json"))
            }
            Self::Workspace(_) | Self::Repository(..)
                if settings.invalid::<Block>(repo_defaults::BLOCK) =>
            {
                Some(format!(
                    "Could not read \"{}\" in settings.json",
                    repo_defaults::BLOCK
                ))
            }
            _ => None,
        }
    }

    /// Names the variables of `profile`; without any it goes.
    pub(super) fn name(
        &self,
        settings: &mut Settings,
        profile: &str,
        vars: Vec<String>,
    ) -> Result<()> {
        if let Some(why) = self.unreadable(settings) {
            return Err(Error::Other(why));
        }
        let mut names = self.names(settings);
        match vars.is_empty() {
            true => names.remove(profile),
            false => names.insert(profile.into(), vars),
        };
        let (Self::Workspace(ws) | Self::Repository(ws, _)) = self else {
            let names = serde_json::to_value(names)?;
            settings.other.insert(BLOCK.into(), names);
            return Ok(());
        };
        repo_defaults::require_workspace(settings, ws)?;
        repo_defaults::set_environments(settings, ws, self.repo(), names);
        Ok(())
    }

    fn repo(&self) -> Option<&str> {
        match self {
            Self::Repository(_, repo) => Some(repo),
            _ => None,
        }
    }

    pub(super) fn values(&self, settings: &Settings, all: &Values) -> Values {
        let named = self.names(settings).into_iter();
        named
            .map(|(profile, names)| {
                let mut vars = all.get(&self.key(&profile)).cloned().unwrap_or_default();
                vars.retain(|name, _| names.contains(name));
                (profile, vars)
            })
            .collect()
    }
}

/// Where `repo` of `workspace`, or all of them, get their environments from, the nearest last.
pub fn places(settings: &Settings, workspace: &str, repo: Option<&str>) -> Vec<Place> {
    let mut found = vec![Place::Everywhere];
    if !repo.is_some_and(|repo| repo_defaults::is_alone(settings, workspace, repo)) {
        found.push(Place::Workspace(workspace.into()));
    }
    found.extend(repo.map(|repo| Place::Repository(workspace.into(), repo.into())));
    found
}

/// What a repository of `workspace`, or all of them, can name; Settings alone tell it.
pub fn environments(settings: &Settings, workspace: &str, repo: Option<&str>) -> Environments {
    let mut found = Environments::new();
    for place in places(settings, workspace, repo) {
        for (profile, vars) in place.names(settings) {
            let vars = vars.into_iter().map(|name| (name, place.level()));
            found.entry(profile).or_default().extend(vars);
        }
    }
    found
}

/// Settings' block that says a person closed environments to agents.
const CLOSED: &str = "envClosed";

pub fn open_to_agents(settings: &Settings) -> bool {
    settings.block(CLOSED) != Some(true)
}

pub fn set_open_to_agents(state: &AppState, open: bool) -> Result<()> {
    (state.change_block(CLOSED, |closed: &mut bool| *closed = !open)).map(drop)
}

/// Drops all values belonging to `workspace`, including its repositories and plugins.
pub(crate) fn remove_workspace(state: &AppState, workspace: &str) -> Result<()> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read_to_change(state)?;
    let had = all.len();
    let of = workspace_keys(workspace);
    let plugin = format!("plugin:ws:{workspace}:");
    all.retain(|key, _| !key.starts_with(&plugin) && !of.iter().any(|of| key.starts_with(of)));
    match all.len() == had {
        true => Ok(()),
        false => write(state, &all),
    }
}

/// Drops allowed secret hosts for `vars` of `profile` that were removed at `place`.
pub(super) fn drop_allowed(state: &AppState, place: &Place, profile: &str, vars: &[String]) {
    let settings = state.get_settings();
    match place {
        Place::Everywhere => {
            let _ = crate::plugins::host::drop_secrets(state, |_| true, profile, vars);
        }
        Place::Workspace(ws) => {
            let roots: Vec<_> = settings
                .workspaces
                .iter()
                .filter(|w| w.id == *ws)
                .flat_map(|w| &w.folders)
                .filter_map(|f| crate::os::canonical(Path::new(f)).ok())
                .collect();
            let _ = crate::plugins::host::drop_secrets(
                state,
                |repo| roots.iter().any(|r| Path::new(repo).starts_with(r)),
                profile,
                vars,
            );
        }
        Place::Repository(_, repo) => {
            let key = crate::plugins::host::repo_key(state, Path::new(repo));
            let key = key.to_string_lossy();
            let _ = crate::plugins::host::drop_secrets(state, |r| r == key.as_ref(), profile, vars);
        }
    }
}

/// Gives the repository at `to` the values of the one at `from`, before Settings name them.
pub(crate) fn copy_repo(state: &AppState, workspace: &str, from: &str, to: &str) -> Result<()> {
    let of = |repo: &str| Place::Repository(workspace.into(), repo.into());
    let names = of(from).names(&state.get_settings());
    if names.is_empty() {
        return Ok(());
    }
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read_to_change(state)?;
    for profile in names.keys() {
        if let Some(vars) = all.get(&of(from).key(profile)).cloned() {
            all.entry(of(to).key(profile)).or_insert(vars);
        }
    }
    write(state, &all)
}

/// Drops the values of `workspace` that Settings no longer name.
pub(crate) fn prune(state: &AppState, workspace: &str) -> Result<()> {
    let _settings = crate::settings::lock(state)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let settings = state.get_settings();
    let block: Block = settings.block(repo_defaults::BLOCK).unwrap_or_default();
    let kept = block.workspaces.get(workspace).into_iter();
    let repos = kept.flat_map(|w| w.exceptions.keys().cloned());
    let mut places: Vec<_> = repos
        .map(|repo| Place::Repository(workspace.into(), repo))
        .collect();
    places.push(Place::Workspace(workspace.into()));
    let named: BTreeSet<_> = (places.iter())
        .flat_map(|p| p.names(&settings).into_keys().map(|name| p.key(&name)))
        .collect();
    let mut all = read_to_change(state)?;
    let had = all.len();
    let of = workspace_keys(workspace);
    let mut pruned = Vec::new();
    all.retain(|key, vars| {
        let keep = named.contains(key) || !of.iter().any(|of| key.starts_with(of));
        if !keep {
            pruned.push((key.clone(), vars.keys().cloned().collect::<Vec<_>>()));
        }
        keep
    });
    if all.len() != had {
        write(state, &all)?;
        for (key, vars) in pruned {
            if let Some(rest) = key.strip_prefix(&of[0]) {
                drop_allowed(state, &Place::Workspace(workspace.into()), rest, &vars);
            } else if let Some(rest) = key.strip_prefix(&of[1])
                && let Some((len, tail)) = rest.split_once(':')
                && let Ok(len) = len.parse::<usize>()
                && let Some((repo, profile)) = tail.split_at_checked(len)
                && let Some(profile) = profile.strip_prefix(':')
            {
                let place = Place::Repository(workspace.into(), repo.into());
                drop_allowed(state, &place, profile, &vars);
            }
        }
    }
    Ok(())
}

/// Up to 0.11.3 the values of one repository in a workspace were kept once for all workspaces.
pub(crate) fn adopt(state: &AppState) -> Result<()> {
    let settings = state.get_settings();
    let block: Block = settings.block(repo_defaults::BLOCK).unwrap_or_default();
    let own: Vec<_> = (block.workspaces.iter())
        .flat_map(|(ws, w)| w.exceptions.iter().map(move |(repo, own)| (ws, repo, own)))
        .filter_map(|(ws, repo, own)| {
            let names = own
                .environments
                .as_ref()
                .filter(|names| !names.is_empty())?;
            Some((Place::Repository(ws.clone(), repo.clone()), repo, names))
        })
        .collect();
    if own.is_empty() {
        return Ok(());
    }
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    let mut old = BTreeSet::new();
    for (place, repo, names) in own {
        let Ok(store) = RepoStore::open(state, Path::new(repo)) else {
            continue;
        };
        let store = store.local.to_string_lossy().into_owned();
        for profile in names.keys() {
            let was = format!("repo:{}:{store}:{profile}", store.len());
            if let Some(vars) = all.get(&was).cloned() {
                all.entry(place.key(profile)).or_insert(vars);
                old.insert(was);
            }
        }
    }
    if old.is_empty() {
        return Ok(());
    }
    all.retain(|key, _| !old.contains(key));
    write(state, &all)
}
