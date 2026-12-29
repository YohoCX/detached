//! Environments for plugins: env store profiles and `http-client[.private].env.json`.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::git::git_common_dir;
pub(super) use crate::git::{checkout_of as repo_root, existing_dir};
use crate::secrets;
use crate::settings::repo_defaults::At;
use crate::state::AppState;

pub(super) const PUBLIC_FILE: &str = "http-client.env.json";
const PRIVATE_FILE: &str = "http-client.private.env.json";
const IN_STORE: &str = "Kept in Detached";
const IN_MEMORY: &str = "Until Detached closes";
pub(super) const SHARED_ENV: &str = "$shared";
const MAX_ENV_FILE_BYTES: u64 = 1 << 20;

#[derive(Default)]
pub(super) struct EnvData {
    /// Empty for what is filled in with no environment.
    pub name: String,
    pub values: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
    /// Where each name is kept, in words.
    pub places: BTreeMap<String, &'static str>,
}

type Envs = BTreeMap<String, EnvData>;

fn named<'a>(envs: &'a mut Envs, name: &str) -> &'a mut EnvData {
    envs.entry(name.to_owned()).or_insert_with(|| EnvData {
        name: name.to_owned(),
        ..EnvData::default()
    })
}

impl EnvData {
    fn has(&self, name: &str) -> bool {
        self.places.contains_key(name)
    }

    /// Where a secret is saved that a public file cannot replace.
    pub fn saved_secret(&self, name: &str) -> Option<&'static str> {
        let place = *self.places.get(name)?;
        [IN_STORE, PRIVATE_FILE].contains(&place).then_some(place)
    }

    /// What does not come from a public file is a secret, which such a file never replaces.
    fn put(&mut self, name: String, value: String, place: &'static str) {
        if place != PUBLIC_FILE {
            self.values.remove(&name);
            self.secrets.insert(name.clone(), value);
        } else if self.secrets.contains_key(&name) {
            return;
        } else {
            self.values.insert(name.clone(), value);
        }
        self.places.insert(name, place);
    }
}

/// The git folder that all worktrees of `path`'s repository share; without one, the folder of `path`.
pub(super) fn repo_key(state: &AppState, path: &Path) -> PathBuf {
    let common = repo_root(path).and_then(|root| {
        let common = git_common_dir(&state.env(), &root).ok()?;
        crate::os::canonical(&common).ok()
    });
    common
        .or_else(|| existing_dir(path))
        .unwrap_or_else(|| path.to_owned())
}

/// Where a file is used: a private one lies in `.git` for all checkouts of its repository, so it is
/// used in the checkout it was opened `from`.
pub fn used_in<'a>(state: &AppState, path: &'a Path, from: Option<&'a Path>) -> &'a Path {
    let private = || {
        let (root, dir) = (repo_root(path)?, existing_dir(path)?);
        Some(dir.starts_with(root.join(".git")))
    };
    from.filter(|from| from.is_dir() && private() == Some(true))
        .filter(|from| repo_key(state, from) == repo_key(state, path))
        .unwrap_or(path)
}

/// The environments for a file or a folder: the env store's profiles and the env files from the
/// repository's root down. What a profile or a private file has is a secret.
pub(super) fn load_all(state: &AppState, at: At) -> Result<Vec<EnvData>> {
    let path = at.path;
    let start = existing_dir(path);
    let repo = repo_root(path);
    let dirs = env_dirs(repo.as_deref(), start.as_deref());

    let mut envs = Envs::new();
    let mut shared = EnvData::default();
    for place in [PUBLIC_FILE, PRIVATE_FILE] {
        for dir in &dirs {
            merge_file(&dir.join(place), place, &mut envs, &mut shared)?;
        }
    }
    let repo = repo.as_deref().map(|path| At { path, ..at });
    load_profiles(state, repo, &mut envs)?;
    let kept = state.plugin_files.kept(&repo_key(state, path));
    for (name, vars) in kept {
        let env = named(&mut envs, &name);
        vars.into_iter().for_each(|(k, v)| env.put(k, v, IN_MEMORY));
    }

    if envs.is_empty() && !shared.places.is_empty() {
        named(&mut envs, "");
    }
    for env in envs.values_mut() {
        for (k, v) in &shared.values {
            if !env.has(k) {
                env.put(k.clone(), v.clone(), PUBLIC_FILE);
            }
        }
        for (k, v) in &shared.secrets {
            if !env.secrets.contains_key(k) {
                env.put(k.clone(), v.clone(), PRIVATE_FILE);
            }
        }
    }
    Ok(envs.into_values().collect())
}

/// The names of the environments a request in `path` may use.
pub fn names<'a>(state: &AppState, path: impl Into<At<'a>>) -> Result<Vec<String>> {
    let all = load_all(state, path.into())?;
    let names = all.into_iter().map(|env| env.name);
    Ok(names.filter(|name| !name.is_empty()).collect())
}

/// The folders whose env files a file in `start` uses, the nearest last.
pub(super) fn env_dirs(repo: Option<&Path>, start: Option<&Path>) -> Vec<PathBuf> {
    let Some(start) = start else {
        return Vec::new();
    };
    let Some(repo) = repo else {
        return vec![start.to_path_buf()];
    };
    // Private files live under `.git/detached/...`; scan from the repository root instead.
    if start.starts_with(repo.join(".git")) || !start.starts_with(repo) {
        return vec![repo.to_path_buf()];
    }
    let mut chain = Vec::new();
    for dir in start.ancestors() {
        chain.push(dir.to_path_buf());
        if dir == repo {
            break;
        }
    }
    chain.reverse();
    chain
}

/// `None` when there is no such file.
pub(super) fn read_file(file: &Path) -> Result<Option<(String, Value)>> {
    let meta = match fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() > MAX_ENV_FILE_BYTES {
        return Err(Error::Other(format!(
            "{} is not a file of at most 1 MB",
            file.display()
        )));
    }
    let wrong = |e: String| Error::Other(format!("{} is not valid JSON: {e}", file.display()));
    let text = String::from_utf8(fs::read(file)?).map_err(|e| wrong(e.to_string()))?;
    let parsed = serde_json::from_str(&text).map_err(|e| wrong(e.to_string()))?;
    Ok(Some((text, parsed)))
}

fn merge_file(
    file: &Path,
    place: &'static str,
    envs: &mut Envs,
    shared: &mut EnvData,
) -> Result<()> {
    let Some((_, Value::Object(root))) = read_file(file)? else {
        return Ok(());
    };
    for (name, val) in root {
        let Value::Object(entries) = val else {
            continue;
        };
        let env = match name == SHARED_ENV {
            true => &mut *shared,
            false => named(envs, &name),
        };
        for (k, v) in entries {
            if let Some(v) = scalar(&v) {
                env.put(k, v, place);
            }
        }
    }
    Ok(())
}

fn load_profiles(state: &AppState, repo: Option<At>, envs: &mut Envs) -> Result<()> {
    let names: Vec<String> = match repo {
        Some(repo) => secrets::listed(state, repo)?.into_keys().collect(),
        None => secrets::profiles(state).into_keys().collect(),
    };
    for name in names {
        let vars = match repo {
            Some(repo) => secrets::values_for(state, &name, repo)?,
            None => secrets::values(state, &name)?,
        };
        let env = named(envs, &name);
        vars.into_iter().for_each(|(k, v)| env.put(k, v, IN_STORE));
    }
    Ok(())
}

fn scalar(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    }
}
