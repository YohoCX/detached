//! Environments that the repositories of a workspace share, under those of a repository.

use std::collections::BTreeMap;
use std::path::Path;

use crate::error::Result;
use crate::settings::repo_defaults::{self, Block};
use crate::state::AppState;
use crate::store::RepoStore;

use super::{
    FILE, Profiles, Scope, Values, check_profile, check_vars, merged, read, scope_key, scope_root,
    write,
};

fn workspace_key(workspace: &str) -> String {
    format!("ws:{}:{workspace}:", workspace.len())
}

pub(super) fn layer(all: &Values, prefix: &str) -> Values {
    all.iter()
        .filter_map(|(k, v)| Some((k.strip_prefix(prefix)?.to_owned(), v.clone())))
        .collect()
}

pub(crate) fn names(layer: &Values) -> Profiles {
    layer
        .iter()
        .map(|(profile, vars)| (profile.clone(), vars.keys().cloned().collect()))
        .collect()
}

/// Sets a profile all repositories of `workspace` share; without variables it goes.
pub fn save_workspace(
    state: &AppState,
    workspace: &str,
    profile: &str,
    vars: &[(String, String)],
) -> Result<()> {
    repo_defaults::require_workspace(&state.get_settings(), workspace)?;
    let prefix = workspace_key(workspace);
    save_layer(state, &prefix, None, profile, vars, |block, names| {
        let ws = block.workspaces.entry(workspace.to_owned()).or_default();
        ws.defaults.environments = (!names.is_empty()).then_some(names);
    })
}

/// Sets a profile of `repo` alone; without variables it goes. The first one takes along what the
/// repository had from its workspace.
pub fn save_repository(
    state: &AppState,
    workspace: &str,
    repo: &str,
    profile: &str,
    vars: &[(String, String)],
) -> Result<()> {
    let root = scope_root(state, Path::new(repo), Scope::Repository)?;
    let prefix = scope_key(&root, Scope::Repository)?;
    let now = repo_defaults::effective(&state.get_settings(), workspace, repo).environments;
    let shared = (!now.is_own()).then(|| workspace_key(workspace));
    let shared = shared.as_deref();
    save_layer(state, &prefix, shared, profile, vars, |block, names| {
        let ws = block.workspaces.entry(workspace.to_owned()).or_default();
        let own = !names.is_empty() || ws.defaults.environments.is_some();
        let ex = ws.exceptions.entry(repo.to_owned()).or_default();
        ex.environments = own.then_some(names);
        if ex.is_empty() {
            ws.exceptions.remove(repo);
        }
    })
}

fn save_layer(
    state: &AppState,
    prefix: &str,
    from: Option<&str>,
    profile: &str,
    vars: &[(String, String)],
    keep: impl FnOnce(&mut Block, Profiles),
) -> Result<()> {
    check_profile(profile)?;
    check_vars(vars)?;
    let settings = crate::settings::lock(state)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    for (name, shared) in from.map(|from| layer(&all, from)).unwrap_or_default() {
        let own = all.entry(format!("{prefix}{name}")).or_default();
        for (var, value) in shared {
            own.entry(var).or_insert(value);
        }
    }
    let key = format!("{prefix}{profile}");
    let values = merged(all.get(&key), vars)?;
    if values.is_empty() {
        all.remove(&key);
    } else {
        all.insert(key, values);
    }
    write(state, &all)?;
    let names = names(&layer(&all, prefix));
    settings.change_block(repo_defaults::BLOCK, |block| keep(block, names))?;
    Ok(())
}

/// Every value in the store, read once.
pub(crate) struct Layers(Values);

impl Layers {
    pub fn read(state: &AppState) -> Result<Self> {
        let lock = state.locks.get(&state.data_dir.join(FILE));
        let _guard = lock.lock().unwrap();
        read(state).map(Self)
    }

    pub fn of_repository(&self, store: &RepoStore) -> Result<Values> {
        Ok(layer(&self.0, &scope_key(&store.local, Scope::Repository)?))
    }

    pub fn of_workspace(&self, workspace: &str) -> Values {
        layer(&self.0, &workspace_key(workspace))
    }
}

/// Makes `profiles` all that the repositories of `workspace` share.
pub(crate) fn set_workspace(state: &AppState, workspace: &str, profiles: Values) -> Result<()> {
    replace(state, &workspace_key(workspace), profiles)
}

pub(crate) fn clear_repository(state: &AppState, repo: &Path) -> Result<()> {
    let root = scope_root(state, repo, Scope::Repository)?;
    replace(state, &scope_key(&root, Scope::Repository)?, Values::new())
}

fn replace(state: &AppState, prefix: &str, profiles: Values) -> Result<()> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    if layer(&all, prefix) == profiles {
        return Ok(());
    }
    all.retain(|k, _| !k.starts_with(prefix));
    let profiles = profiles.into_iter();
    all.extend(profiles.map(|(name, vars)| (format!("{prefix}{name}"), vars)));
    write(state, &all)
}

/// What `path` has from its workspace, unless its repository has environments of its own.
pub(super) fn shared(state: &AppState, all: &Values, path: &Path) -> Values {
    let settings = state.get_settings();
    let Some((workspace, repo)) = repo_defaults::place(&settings, path) else {
        return Values::new();
    };
    let now = repo_defaults::effective(&settings, &workspace, &repo).environments;
    if now.is_own() {
        return Values::new();
    }
    let mut shared = layer(all, &workspace_key(&workspace));
    shared.retain(|profile, _| now.value.contains_key(profile));
    shared
}

/// The profiles a repository's checkouts get: the shared ones under its own.
pub(super) fn repository(state: &AppState, all: &Values, path: &Path) -> Result<Profiles> {
    let root = scope_root(state, path, Scope::Repository)?;
    let mut found: BTreeMap<_, BTreeMap<_, _>> = shared(state, all, path);
    for (profile, vars) in layer(all, &scope_key(&root, Scope::Repository)?) {
        found.entry(profile).or_default().extend(vars);
    }
    Ok(names(&found))
}
