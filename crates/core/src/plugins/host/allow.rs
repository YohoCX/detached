//! Where the secrets of a repository may go: scheme, host and port, by the name of the secret and its
//! environment. No values.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;

use serde::{Deserialize, Serialize};
use ureq::http::Uri;

use crate::error::{Error, Result};
use crate::hash::sha256_hex;
use crate::state::AppState;
use crate::store::atomic;

pub(crate) const FILE: &str = "plugin-secret-hosts.json";

/// Scheme, host and port, without the port when it is the scheme's own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Origin(String);

impl Origin {
    /// Its errors do not name what the address is made of: that may be a secret.
    pub fn parse(url: &str) -> Result<Self> {
        let other = |text: &str| Error::Other(text.into());
        let uri: Uri = url.parse().map_err(|_| other("The address is not a URL"))?;
        let scheme = uri.scheme_str().unwrap_or_default().to_ascii_lowercase();
        let own = match scheme.as_str() {
            "http" => 80,
            "https" => 443,
            _ => return Err(other("The address needs http:// or https://")),
        };
        let host = uri.host().unwrap_or_default().to_ascii_lowercase();
        if host.is_empty() {
            return Err(other("The address needs a host"));
        }
        Ok(Self(match uri.port_u16().filter(|port| *port != own) {
            Some(port) => format!("{scheme}://{host}:{port}"),
            None => format!("{scheme}://{host}"),
        }))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// For an address made of a secret, which the file must not say.
    fn hashed(&self) -> String {
        format!("sha256:{}", sha256_hex(&self.0))
    }
}

/// One address a secret may be sent to in a repository.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SecretHost {
    pub repo: String,
    pub secret: String,
    pub origin: String,
}

impl SecretHost {
    /// Splits `NAME of env` into `(env, name)`.
    pub fn split_secret(&self) -> (&str, &str) {
        match self.secret.rsplit_once(" of ") {
            Some((name, env)) => (env, name),
            None => ("", &self.secret),
        }
    }

    pub fn display_origin(&self) -> &str {
        if self.origin.starts_with("sha256:") {
            "An address made of a secret"
        } else {
            &self.origin
        }
    }

    pub fn repo_name(&self) -> &str {
        let path = Path::new(&self.repo);
        let dir = if path.file_name().is_some_and(|n| n == ".git") {
            path.parent().unwrap_or(path)
        } else {
            path
        };
        dir.file_name()
            .and_then(|n| n.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(&self.repo)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct AllowFile {
    #[serde(default)]
    repos: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
}

/// Lists allowed secret addresses, optionally filtered to one repository path.
pub fn list(state: &AppState, repo: Option<&Path>) -> Result<Vec<SecretHost>> {
    let filter = repo.map(|p| {
        super::env::repo_key(state, p)
            .to_string_lossy()
            .into_owned()
    });
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let file = load(&path)?;
    let mut out = Vec::new();
    for (repo_key, secrets) in file.repos {
        if filter
            .as_deref()
            .is_some_and(|want| want != repo_key.as_str())
        {
            continue;
        }
        for (secret, origins) in secrets {
            for origin in origins {
                out.push(SecretHost {
                    repo: repo_key.clone(),
                    secret: secret.clone(),
                    origin,
                });
            }
        }
    }
    Ok(out)
}

/// Removes one allowed secret address.
pub fn remove(state: &AppState, entry: &SecretHost) -> Result<()> {
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load(&path)?;
    let Some(secrets) = file.repos.get_mut(&entry.repo) else {
        return Ok(());
    };
    let Some(origins) = secrets.get_mut(&entry.secret) else {
        return Ok(());
    };
    if !origins.remove(&entry.origin) {
        return Ok(());
    }
    if origins.is_empty() {
        secrets.remove(&entry.secret);
    }
    if secrets.is_empty() {
        file.repos.remove(&entry.repo);
    }
    fs::create_dir_all(&state.data_dir)?;
    atomic(&path, &serde_json::to_vec_pretty(&file)?)
}

/// Drops allowed addresses for `vars` of `profile`, for matching `repos` (or all when `None`).
pub(crate) fn drop_secrets(
    state: &AppState,
    matches_repo: impl Fn(&str) -> bool,
    profile: &str,
    vars: &[String],
) -> Result<()> {
    if vars.is_empty() {
        return Ok(());
    }
    let keys: Vec<String> = vars.iter().map(|v| format!("{v} of {profile}")).collect();
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load(&path)?;
    let mut changed = false;
    file.repos.retain(|repo, secrets| {
        if matches_repo(repo) {
            for key in &keys {
                changed |= secrets.remove(key).is_some();
            }
        }
        !secrets.is_empty()
    });
    if !changed {
        return Ok(());
    }
    fs::create_dir_all(&state.data_dir)?;
    atomic(&path, &serde_json::to_vec_pretty(&file)?)
}

/// `secret` is named with its environment, as `whose` does; a yes from before that opens nothing.
pub(super) fn is_allowed(
    state: &AppState,
    repo: &str,
    secret: &str,
    origin: &Origin,
) -> Result<bool> {
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let file = load(&path)?;
    let origins = file.repos.get(repo).and_then(|all| all.get(secret));
    Ok(origins.is_some_and(|o| o.contains(origin.as_str()) || o.contains(&origin.hashed())))
}

/// `hidden`: the address is made of a secret.
pub(super) fn allow(
    state: &AppState,
    repo: &str,
    secret: &str,
    origin: &Origin,
    hidden: bool,
) -> Result<()> {
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    let mut file = load(&path)?;
    let secrets = file.repos.entry(repo.to_owned()).or_default();
    let added = secrets
        .entry(secret.to_owned())
        .or_default()
        .insert(match hidden {
            true => origin.hashed(),
            false => origin.as_str().to_owned(),
        });
    if !added {
        return Ok(());
    }
    fs::create_dir_all(&state.data_dir)?;
    atomic(&path, &serde_json::to_vec_pretty(&file)?)
}

fn load(path: &Path) -> Result<AllowFile> {
    match fs::read(path) {
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).unwrap_or_default()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(AllowFile::default()),
        Err(e) => Err(e.into()),
    }
}
