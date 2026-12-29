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

#[derive(Default, Serialize, Deserialize)]
struct AllowFile {
    #[serde(default)]
    repos: BTreeMap<String, BTreeMap<String, BTreeSet<String>>>,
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
