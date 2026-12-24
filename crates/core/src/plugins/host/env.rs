//! Environments for plugins: env store profiles and `http-client[.private].env.json`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::git::git_common_dir;
use crate::plugins::files::Keep;
use crate::secrets;
use crate::state::AppState;

const PUBLIC_FILE: &str = "http-client.env.json";
const PRIVATE_FILE: &str = "http-client.private.env.json";
const SHARED_ENV: &str = "$shared";
const MAX_ENV_FILE_BYTES: u64 = 1 << 20;

#[derive(Clone, Debug, Default)]
pub(super) struct EnvData {
    pub name: String,
    pub values: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
}

/// The nearest folder of `path` that exists; a plugin may name a file that is not there.
fn existing_dir(path: &Path) -> Option<PathBuf> {
    let dir = path.ancestors().find(|dir| dir.is_dir())?;
    crate::os::canonical(dir).ok()
}

pub(super) fn repo_root(path: &Path) -> Option<PathBuf> {
    let dir = existing_dir(path)?;
    let root = dir.ancestors().find(|dir| dir.join(".git").exists())?;
    Some(root.to_owned())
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

/// The environments for a file or a folder: the env store's profiles and the env files from the
/// repository's root down. What a profile or a private file has is a secret.
pub(super) fn load_all(state: &AppState, path: &Path) -> Result<Vec<EnvData>> {
    let start = existing_dir(path);
    let repo = repo_root(path);
    let dirs = env_dirs(repo.as_deref(), start.as_deref());

    let mut envs: BTreeMap<String, EnvData> = BTreeMap::new();
    let mut shared_public = BTreeMap::new();
    let mut shared_private = BTreeMap::new();

    for dir in &dirs {
        merge_file(&dir.join(PUBLIC_FILE), false, &mut envs, &mut shared_public)?;
    }
    for dir in &dirs {
        merge_file(
            &dir.join(PRIVATE_FILE),
            true,
            &mut envs,
            &mut shared_private,
        )?;
    }
    load_profiles(state, repo.as_deref(), &mut envs)?;

    for env in envs.values_mut() {
        for (k, v) in &shared_public {
            if !env.secrets.contains_key(k) && !env.values.contains_key(k) {
                env.values.insert(k.clone(), v.clone());
            }
        }
        for (k, v) in &shared_private {
            if !env.secrets.contains_key(k) {
                env.values.remove(k);
                env.secrets.insert(k.clone(), v.clone());
            }
        }
        for key in env.secrets.keys() {
            env.values.remove(key);
        }
    }
    Ok(envs.into_values().collect())
}

/// The names of the environments a request in `path` may use.
pub fn names(state: &AppState, path: &Path) -> Result<Vec<String>> {
    let all = load_all(state, path)?;
    Ok(all.into_iter().map(|env| env.name).collect())
}

/// Gives the variable `name` a value in `environment` for the files beside `path`.
pub fn keep(
    _state: &AppState,
    _path: &Path,
    _environment: Option<&str>,
    (_name, _value): (&str, &str),
    _to: Keep,
) -> Result<()> {
    Err(Error::Other("Not built yet".into()))
}

fn env_dirs(repo: Option<&Path>, start: Option<&Path>) -> Vec<PathBuf> {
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

fn merge_file(
    file: &Path,
    private: bool,
    envs: &mut BTreeMap<String, EnvData>,
    shared: &mut BTreeMap<String, String>,
) -> Result<()> {
    let meta = match fs::symlink_metadata(file) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.into()),
    };
    if !meta.is_file() || meta.len() > MAX_ENV_FILE_BYTES {
        return Err(Error::Other(format!(
            "{} is not a file of at most 1 MB",
            file.display()
        )));
    }
    let bytes = fs::read(file)?;
    let parsed: Value = serde_json::from_slice(&bytes)
        .map_err(|e| Error::Other(format!("{}: {e}", file.display())))?;
    let Some(root) = parsed.as_object() else {
        return Ok(());
    };
    for (name, val) in root {
        let Some(entries) = val.as_object() else {
            continue;
        };
        if name == SHARED_ENV {
            for (k, v) in entries {
                if let Some(s) = scalar(v) {
                    shared.insert(k.clone(), s);
                }
            }
            continue;
        }
        let env = envs.entry(name.clone()).or_insert_with(|| EnvData {
            name: name.clone(),
            ..EnvData::default()
        });
        for (k, v) in entries {
            let Some(s) = scalar(v) else {
                continue;
            };
            if private {
                env.values.remove(k);
                env.secrets.insert(k.clone(), s);
            } else if !env.secrets.contains_key(k) {
                env.values.insert(k.clone(), s);
            }
        }
    }
    Ok(())
}

fn load_profiles(
    state: &AppState,
    repo: Option<&Path>,
    envs: &mut BTreeMap<String, EnvData>,
) -> Result<()> {
    let mut names: BTreeSet<String> = secrets::profiles(state).into_keys().collect();
    if let Some(repo) = repo {
        let layers = secrets::overrides(state, repo)?;
        names.extend(layers.into_iter().flat_map(BTreeMap::into_keys));
    }
    for name in names {
        let vars = match repo {
            Some(repo) => secrets::values_for(state, &name, repo)?,
            None => secrets::values(state, &name)?,
        };
        let env = envs.entry(name.clone()).or_insert_with(|| EnvData {
            name: name.clone(),
            ..EnvData::default()
        });
        for (k, v) in vars {
            env.values.remove(&k);
            env.secrets.insert(k, v);
        }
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
