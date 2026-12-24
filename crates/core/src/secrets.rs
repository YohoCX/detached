//! The env store: each profile's variable names in Settings, their values encrypted in
//! `data/secrets` under a key kept in the credential store or the Linux host's data directory.

use std::collections::BTreeMap;
use std::path::Path;

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

use crate::base64;
use crate::error::{Error, Result};
use crate::settings::repo_defaults;
use crate::state::AppState;

mod defaults;
pub(crate) use defaults::{Layers, clear_repository, names, set_workspace};
pub use defaults::{save_repository, save_workspace};

/// Settings' block: profile -> its variables' names.
pub const BLOCK: &str = "envProfiles";
const KEY: &str = "env-store-key";
const FILE: &str = "secrets";
#[cfg(target_os = "linux")]
const HOST_KEY: &str = "env-store.key";

pub(crate) type Values = BTreeMap<String, BTreeMap<String, String>>;
pub type Profiles = BTreeMap<String, Vec<String>>;

/// Each profile's variable names.
pub fn profiles(state: &AppState) -> Profiles {
    state.get_settings().block(BLOCK).unwrap_or_default()
}

/// `profile`'s variables with their values, by name.
pub fn values(state: &AppState, profile: &str) -> Result<Vec<(String, String)>> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let names = profiles(state).remove(profile);
    let names = names.ok_or_else(|| Error::Other(format!("No env profile \"{profile}\".")))?;
    let mut all = read(state)?;
    let mut values = all.remove(profile).unwrap_or_default();
    let take = |n: String| values.remove(&n).map(|v| (n, v));
    Ok(names.into_iter().filter_map(take).collect())
}

/// Sets `profile` to `vars`; an empty value keeps the one stored under that name.
pub fn save(state: &AppState, profile: &str, vars: &[(String, String)]) -> Result<()> {
    check_profile(profile)?;
    check_vars(vars)?;
    let settings = crate::settings::lock(state)?;
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    let old = all.remove(profile).unwrap_or_default();
    let kept = |(n, v): &(String, String)| match v.is_empty() {
        true => old.get(n).map(|v| (n.clone(), v.clone())),
        false => Some((n.clone(), v.clone())),
    };
    let values: BTreeMap<_, _> = vars.iter().filter_map(kept).collect();
    if let Some((n, _)) = vars.iter().find(|(n, _)| !values.contains_key(n)) {
        return Err(Error::Other(format!("{n} needs a value.")));
    }
    let names: Vec<String> = values.keys().cloned().collect();
    all.insert(profile.into(), values);
    write(state, &all)?;
    settings.change_block(BLOCK, |profiles: &mut Profiles| {
        profiles.insert(profile.into(), names);
    })?;
    Ok(())
}

/// Sets one variable of `profile` and makes the profile when it is not there.
pub fn set(state: &AppState, profile: &str, name: &str, value: &str) -> Result<()> {
    let mut vars = match profiles(state).contains_key(profile) {
        true => values(state, profile)?,
        false => Vec::new(),
    };
    vars.retain(|(known, _)| known != name);
    vars.push((name.into(), value.into()));
    save(state, profile, &vars)
}

pub(crate) fn check_profile(profile: &str) -> Result<()> {
    if profile.is_empty()
        || !profile
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
    {
        return Err(Error::Other(format!(
            "\"{profile}\" is not a profile name: letters, digits, '.', '_' or '-'."
        )));
    }
    Ok(())
}

pub(crate) fn check_var_name(name: &str) -> Result<()> {
    let first = name.as_bytes().first().is_some_and(|b| !b.is_ascii_digit());
    if !first || !name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
        return Err(Error::Other(format!("\"{name}\" is not a variable name.")));
    }
    Ok(())
}

fn check_vars(vars: &[(String, String)]) -> Result<()> {
    for (name, value) in vars {
        check_var_name(name)?;
        if value.contains('\0') {
            return Err(Error::Other(format!("{name} contains a NUL byte.")));
        }
    }
    Ok(())
}

fn plugin_key(scope: &crate::plugins::Scope, plugin_id: &str) -> Result<String> {
    crate::plugins::id(plugin_id)?;
    match scope {
        crate::plugins::Scope::Global => Ok(format!("plugin:global:{plugin_id}")),
        crate::plugins::Scope::Workspace(ws) => {
            crate::plugins::id(ws)?;
            Ok(format!("plugin:ws:{ws}:{plugin_id}"))
        }
    }
}

/// Names of secrets currently saved for `(scope, plugin_id)`; values never leave core.
pub fn plugin_names(
    state: &AppState,
    scope: &crate::plugins::Scope,
    plugin_id: &str,
) -> Result<Vec<String>> {
    let key = plugin_key(scope, plugin_id)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let all = read(state)?;
    Ok(all
        .get(&key)
        .map(|m| m.keys().cloned().collect())
        .unwrap_or_default())
}

pub(crate) fn plugin_values(
    state: &AppState,
    scope: &crate::plugins::Scope,
    plugin_id: &str,
) -> Result<BTreeMap<String, String>> {
    let key = plugin_key(scope, plugin_id)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    Ok(all.remove(&key).unwrap_or_default())
}

/// Updates `(scope, plugin_id)`'s secrets: `Some(non_empty)` sets, `None` clears, `Some("")` keeps.
pub fn save_plugin(
    state: &AppState,
    scope: &crate::plugins::Scope,
    plugin_id: &str,
    vars: &[(String, Option<String>)],
) -> Result<()> {
    let key = plugin_key(scope, plugin_id)?;
    for (name, value) in vars {
        check_var_name(name)?;
        if let Some(v) = value
            && v.contains('\0')
        {
            return Err(Error::Other(format!("{name} contains a NUL byte.")));
        }
    }
    let changed = {
        let lock = state.locks.get(&state.data_dir.join(FILE));
        let _guard = lock.lock().unwrap();
        let mut all = read(state)?;
        let old = all.get(&key).cloned().unwrap_or_default();
        let mut values = old.clone();
        for (name, value) in vars {
            match value {
                Some(v) if !v.is_empty() => {
                    values.insert(name.clone(), v.clone());
                }
                None => {
                    values.remove(name);
                }
                Some(_) => {}
            }
        }
        if values == old {
            false
        } else {
            if values.is_empty() {
                all.remove(&key);
            } else {
                all.insert(key, values);
            }
            write(state, &all)?;
            true
        }
    };
    if changed {
        state.plugin_rpc.stop(scope, plugin_id);
        state.plugin_mcp.stop(scope, plugin_id);
        crate::plugins::mcp::clear_cache(state, scope, plugin_id);
    }
    Ok(())
}

pub(crate) fn remove_plugin(
    state: &AppState,
    scope: &crate::plugins::Scope,
    plugin_id: &str,
) -> Result<()> {
    let key = plugin_key(scope, plugin_id)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    if all.remove(&key).is_some() {
        write(state, &all)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Scope {
    Repository,
    Worktree,
}

fn scope_key(path: &Path, scope: Scope) -> Result<String> {
    let path = path
        .to_str()
        .ok_or_else(|| Error::Other("The checkout path is not UTF-8".into()))?;
    let prefix = match scope {
        Scope::Repository => "repo",
        Scope::Worktree => "tree",
    };
    Ok(format!("{prefix}:{}:{path}:", path.len()))
}

fn scope_root(state: &AppState, path: &Path, scope: Scope) -> Result<std::path::PathBuf> {
    match scope {
        Scope::Repository => Ok(crate::store::RepoStore::open(state, path)?.local),
        Scope::Worktree => Ok(path.canonicalize()?),
    }
}

/// The names a checkout has over those of everywhere: its repository's, shared ones too, and its own.
pub fn overrides(state: &AppState, path: &Path) -> Result<[Profiles; 2]> {
    let tree = scope_key(&scope_root(state, path, Scope::Worktree)?, Scope::Worktree)?;
    let all = read(state)?;
    let repo = defaults::repository(state, &all, path)?;
    Ok([repo, names(&defaults::layer(&all, &tree))])
}

/// `vars` as they are saved over `old`: an empty value keeps the one it has.
fn merged(
    old: Option<&BTreeMap<String, String>>,
    vars: &[(String, String)],
) -> Result<BTreeMap<String, String>> {
    let mut values = BTreeMap::new();
    for (name, value) in vars {
        let value = if value.is_empty() {
            old.and_then(|old| old.get(name))
                .cloned()
                .ok_or_else(|| Error::Other(format!("{name} needs a value.")))?
        } else {
            value.clone()
        };
        values.insert(name.clone(), value);
    }
    Ok(values)
}

pub fn save_override(
    state: &AppState,
    path: &Path,
    scope: Scope,
    profile: &str,
    vars: &[(String, String)],
) -> Result<()> {
    if scope == Scope::Repository
        && let Some((ws, repo)) = repo_defaults::place(&state.get_settings(), path)
    {
        return save_repository(state, &ws, &repo, profile, vars);
    }
    check_profile(profile)?;
    check_vars(vars)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let key = scope_key(&scope_root(state, path, scope)?, scope)? + profile;
    let mut all = read(state)?;
    let values = merged(all.get(&key), vars)?;
    if values.is_empty() {
        if all.remove(&key).is_none() {
            return Ok(());
        }
    } else {
        all.insert(key, values);
    }
    write(state, &all)
}

pub(crate) fn clear_worktree(state: &AppState, canonical: &Path) -> Result<()> {
    let key = scope_key(canonical, Scope::Worktree)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    let len = all.len();
    all.retain(|k, _| !k.starts_with(&key));
    if all.len() != len {
        write(state, &all)?;
    }
    Ok(())
}

pub fn values_for(state: &AppState, profile: &str, path: &Path) -> Result<Vec<(String, String)>> {
    check_profile(profile)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    let names = profiles(state).remove(profile);
    let mut found = names.is_some();
    let mut values = BTreeMap::new();
    if let Some(names) = &names {
        values.extend(
            all.remove(profile)
                .unwrap_or_default()
                .into_iter()
                .filter(|(k, _)| names.contains(k)),
        );
    }
    let mut layers = vec![defaults::shared(state, &all, path).remove(profile)];
    for scope in [Scope::Repository, Scope::Worktree] {
        if let Ok(root) = scope_root(state, path, scope) {
            layers.push(all.remove(&(scope_key(&root, scope)? + profile)));
        }
    }
    for layer in layers.into_iter().flatten() {
        found = true;
        values.extend(layer);
    }
    if !found {
        return Err(Error::Other(format!("No env profile \"{profile}\".")));
    }
    Ok(values.into_iter().collect())
}

pub fn remove(state: &AppState, profile: &str) -> Result<()> {
    let settings = crate::settings::lock(state)?;
    let path = state.data_dir.join(FILE);
    let lock = state.locks.get(&path);
    let _guard = lock.lock().unwrap();
    let mut all = read(state)?;
    if all.remove(profile).is_some() {
        write(state, &all)?;
    }
    settings.change_block(BLOCK, |profiles: &mut Profiles| {
        profiles.remove(profile);
    })?;
    Ok(())
}

fn cipher(state: &AppState, create: bool) -> Result<Option<LessSafeKey>> {
    #[cfg(target_os = "linux")]
    if let Some(bytes) = host_key(state, create)? {
        return make_cipher(&bytes).map(Some);
    }
    let Some(bytes) = keyring_key(state, create)? else {
        return Ok(None);
    };
    make_cipher(&bytes).map(Some)
}

fn keyring_key(state: &AppState, create: bool) -> Result<Option<Vec<u8>>> {
    let bytes = match state
        .tokens
        .get(KEY)
        .map_err(|_| credentials_unavailable())?
    {
        Some(k) => base64::decode(k).map_err(|_| failed())?,
        None if !create => return Ok(None),
        None => {
            let k = new_key()?;
            state
                .tokens
                .set(KEY, &base64::encode(&k))
                .map_err(|_| credentials_unavailable())?;
            k.to_vec()
        }
    };
    Ok(Some(bytes))
}

fn new_key() -> Result<[u8; 32]> {
    let mut key = [0; 32];
    SystemRandom::new().fill(&mut key).map_err(|_| failed())?;
    Ok(key)
}

fn make_cipher(bytes: &[u8]) -> Result<LessSafeKey> {
    let key = UnboundKey::new(&CHACHA20_POLY1305, bytes).map_err(|_| failed())?;
    Ok(LessSafeKey::new(key))
}

#[cfg(target_os = "linux")]
pub fn prepare_host_key(state: &AppState) -> Result<()> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    host_key(state, false).map(drop)
}

#[cfg(target_os = "linux")]
fn host_key(state: &AppState, create: bool) -> Result<Option<Vec<u8>>> {
    use std::io::{ErrorKind, Read, Write};
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    let path = state.data_dir.join(HOST_KEY);
    match std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(&path)
    {
        Ok(file) => {
            let meta = file.metadata()?;
            if !meta.is_file() || meta.permissions().mode() & 0o077 != 0 || meta.len() != 32 {
                return Err(Error::Other(
                    "The host env store key must be a private 32-byte file.".into(),
                ));
            }
            let mut key = [0; 32];
            (&file).read_exact(&mut key)?;
            return Ok(Some(key.to_vec()));
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    if !state.host_env_key {
        return Ok(None);
    }
    let key = match std::fs::read(state.data_dir.join(FILE)) {
        Ok(mut data) => {
            let key = keyring_key(state, false)?.ok_or_else(missing_key)?;
            decrypt(&mut data, make_cipher(&key)?)?;
            key
        }
        Err(e) if e.kind() == ErrorKind::NotFound => {
            if !create {
                return Ok(None);
            }
            new_key()?.to_vec()
        }
        Err(e) => return Err(e.into()),
    };
    std::fs::create_dir_all(&state.data_dir)?;
    let mut tmp = tempfile::NamedTempFile::new_in(&state.data_dir)?;
    tmp.write_all(&key)?;
    tmp.as_file().sync_all()?;
    tmp.persist_noclobber(path).map_err(|e| e.error)?;
    Ok(Some(key))
}

fn credentials_unavailable() -> Error {
    Error::Other(
        "The env store cannot access the system credential store. Check that it is running and unlocked."
            .into(),
    )
}

fn failed() -> Error {
    Error::Other("The env store cannot be read: its key does not open it.".into())
}

fn missing_key() -> Error {
    Error::Other("The env store's key is gone from the system's credential store.".into())
}

fn read(state: &AppState) -> Result<Values> {
    let mut data = match std::fs::read(state.data_dir.join(FILE)) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Values::new()),
        Err(e) => return Err(e.into()),
    };
    let key = cipher(state, false)?.ok_or_else(missing_key)?;
    decrypt(&mut data, key)
}

fn decrypt(data: &mut [u8], key: LessSafeKey) -> Result<Values> {
    let (nonce, sealed) = data.split_at_mut_checked(NONCE_LEN).ok_or_else(failed)?;
    let nonce = Nonce::try_assume_unique_for_key(nonce).map_err(|_| failed())?;
    let plain = key
        .open_in_place(nonce, Aad::empty(), sealed)
        .map_err(|_| failed())?;
    serde_json::from_slice(plain).map_err(|_| failed())
}

fn write(state: &AppState, all: &Values) -> Result<()> {
    let key = cipher(state, true)?.ok_or_else(failed)?;
    let mut nonce = [0; NONCE_LEN];
    SystemRandom::new().fill(&mut nonce).map_err(|_| failed())?;
    let mut sealed = serde_json::to_vec(all)?;
    let n = Nonce::assume_unique_for_key(nonce);
    (key.seal_in_place_append_tag(n, Aad::empty(), &mut sealed)).map_err(|_| failed())?;
    std::fs::create_dir_all(&state.data_dir)?;
    crate::store::atomic(&state.data_dir.join(FILE), &[&nonce[..], &sealed].concat())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testutil::Sandbox;

    fn vars(v: &[(&str, &str)]) -> Vec<(String, String)> {
        v.iter()
            .map(|(n, v)| (n.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn values_stay_out_of_settings_and_the_file_and_an_empty_one_keeps_the_old() {
        let sb = Sandbox::new();
        let secret = "not-a-real-secret-4711";
        save(
            &sb.state,
            "dev",
            &vars(&[("API_TOKEN", secret), ("PORT", "3000")]),
        )
        .unwrap();
        assert_eq!(
            values(&sb.state, "dev").unwrap(),
            vars(&[("API_TOKEN", secret), ("PORT", "3000")])
        );
        let settings = std::fs::read_to_string(sb.state.config_dir.join("settings.json")).unwrap();
        assert!(
            settings.contains("API_TOKEN") && !settings.contains(secret),
            "{settings}"
        );
        let file = std::fs::read(sb.state.data_dir.join(FILE)).unwrap();
        assert!(!String::from_utf8_lossy(&file).contains(secret));
        save(&sb.state, "dev", &vars(&[("API_TOKEN", ""), ("HOST", "h")])).unwrap();
        assert_eq!(
            values(&sb.state, "dev").unwrap(),
            vars(&[("API_TOKEN", secret), ("HOST", "h")])
        );
        assert!(save(&sb.state, "dev", &vars(&[("NEW", "")])).is_err());
        assert!(save(&sb.state, "dev", &vars(&[("1X", "v")])).is_err());
        assert!(save(&sb.state, "a b", &vars(&[])).is_err());
        remove(&sb.state, "dev").unwrap();
        assert!(values(&sb.state, "dev").is_err());
        assert!(profiles(&sb.state).is_empty());
    }

    #[test]
    fn repository_and_checkout_overrides_merge_in_order() {
        let sb = Sandbox::new();
        let repo = sb.clone_pair("api");
        let tree = sb.path("tree");
        sb.git(
            &repo,
            &["worktree", "add", "-b", "topic", tree.to_str().unwrap()],
        );
        save(&sb.state, "dev", &vars(&[("A", "global"), ("B", "global")])).unwrap();
        save_override(
            &sb.state,
            &repo,
            Scope::Repository,
            "dev",
            &vars(&[("B", "repo"), ("C", "repo")]),
        )
        .unwrap();
        save_override(
            &sb.state,
            &tree,
            Scope::Worktree,
            "dev",
            &vars(&[("C", "tree")]),
        )
        .unwrap();
        assert_eq!(
            values_for(&sb.state, "dev", &repo).unwrap(),
            vars(&[("A", "global"), ("B", "repo"), ("C", "repo")])
        );
        assert_eq!(
            values_for(&sb.state, "dev", &tree).unwrap(),
            vars(&[("A", "global"), ("B", "repo"), ("C", "tree")])
        );
        assert_eq!(
            values(&sb.state, "dev").unwrap(),
            vars(&[("A", "global"), ("B", "global")])
        );
    }

    #[test]
    fn without_its_key_the_store_says_so() {
        let sb = Sandbox::new();
        save(&sb.state, "dev", &vars(&[("A", "b")])).unwrap();
        sb.state.tokens.delete(KEY).unwrap();
        let e = values(&sb.state, "dev").unwrap_err().to_string();
        assert!(e.contains("key is gone"), "{e}");
    }

    #[test]
    fn an_invalid_store_does_not_disclose_its_plaintext() {
        let sb = Sandbox::new();
        save(&sb.state, "dev", &vars(&[("TOKEN", "b")])).unwrap();
        let mut nonce = [0; NONCE_LEN];
        SystemRandom::new().fill(&mut nonce).unwrap();
        let mut invalid = br#"{"dev":"sensitive-text"}"#.to_vec();
        cipher(&sb.state, false)
            .unwrap()
            .unwrap()
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::empty(),
                &mut invalid,
            )
            .unwrap();
        std::fs::write(
            sb.state.data_dir.join(FILE),
            [&nonce[..], &invalid].concat(),
        )
        .unwrap();
        let error = values(&sb.state, "dev").unwrap_err().to_string();
        assert_eq!(error, failed().to_string());
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn the_host_env_key_survives_restart_without_the_keyring() {
        use std::os::unix::fs::PermissionsExt;

        let Sandbox { state, dir: _dir } = Sandbox::new();
        let expected = vars(&[("A", "b")]);
        save(&state, "dev", &expected).unwrap();
        let encrypted = std::fs::read(state.data_dir.join(FILE)).unwrap();
        let mut host = AppState::new(
            state.config_dir.clone(),
            state.get_settings(),
            state.env(),
            state.tokens.clone(),
        );
        host.use_host_env_key();
        prepare_host_key(&host).unwrap();
        assert_eq!(std::fs::read(state.data_dir.join(FILE)).unwrap(), encrypted);
        let private = std::fs::metadata(state.data_dir.join(HOST_KEY)).unwrap();
        assert_eq!(private.permissions().mode() & 0o777, 0o600);
        drop(host);
        state.tokens.delete(KEY).unwrap();
        assert_eq!(values(&state, "dev").unwrap(), expected);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_host_can_save_a_new_profile_without_a_keyring_but_cannot_replace_a_lost_key() {
        let mut sb = Sandbox::new();
        let expected = vars(&[("A", "b")]);
        save(&sb.state, "old", &expected).unwrap();
        sb.state.tokens.delete(KEY).unwrap();
        sb.state.use_host_env_key();
        let key = sb.state.data_dir.join(HOST_KEY);
        assert!(prepare_host_key(&sb.state).is_err());
        assert!(!key.exists());
        sb.state.tokens.set(KEY, &base64::encode(&[0; 32])).unwrap();
        assert!(prepare_host_key(&sb.state).is_err());
        assert!(!key.exists());
        sb.state.tokens.delete(KEY).unwrap();
        std::fs::remove_file(sb.state.data_dir.join(FILE)).unwrap();
        save(&sb.state, "new", &expected).unwrap();
        assert!(key.is_file());
        assert!(sb.state.tokens.get(KEY).unwrap().is_none());
        assert_eq!(values(&sb.state, "new").unwrap(), expected);
    }

    #[test]
    fn plugin_secrets_are_scoped_isolated_from_profiles_and_removable() {
        use crate::plugins::Scope as PluginScope;

        let sb = Sandbox::new();
        let global = PluginScope::Global;
        let ws_a = PluginScope::Workspace("ws-a".into());
        let ws_b = PluginScope::Workspace("ws-b".into());
        assert!(save_plugin(&sb.state, &global, "", &[]).is_err());
        assert!(save_plugin(&sb.state, &global, "bad:id", &[]).is_err());
        assert!(plugin_names(&sb.state, &global, "bad:id").is_err());
        assert!(
            save_plugin(
                &sb.state,
                &PluginScope::Workspace("bad:ws".into()),
                "demo",
                &[]
            )
            .is_err()
        );

        // No-op save does not write data/secrets or create a keyring key.
        save_plugin(
            &sb.state,
            &global,
            "demo",
            &[("API_URL".into(), Some(String::new()))],
        )
        .unwrap();
        assert!(!sb.state.data_dir.join(FILE).exists());
        assert!(sb.state.tokens.get(KEY).unwrap().is_none());

        // Same plugin id across global and two workspaces stays isolated and never enters profiles.
        save_plugin(
            &sb.state,
            &global,
            "demo",
            &[
                ("API_KEY".into(), Some("global-secret".into())),
                ("API_URL".into(), Some("https://custom.example".into())),
            ],
        )
        .unwrap();
        save_plugin(
            &sb.state,
            &ws_a,
            "demo",
            &[("API_KEY".into(), Some("ws-a-secret".into()))],
        )
        .unwrap();
        save_plugin(
            &sb.state,
            &ws_b,
            "demo",
            &[("API_KEY".into(), Some("ws-b-secret".into()))],
        )
        .unwrap();
        assert!(profiles(&sb.state).is_empty());
        assert!(values(&sb.state, "demo").is_err());

        // A user env profile with the same name ("demo") does not collide with plugin secrets.
        save(&sb.state, "demo", &vars(&[("API_KEY", "profile-secret")])).unwrap();
        assert_eq!(
            values(&sb.state, "demo").unwrap(),
            vars(&[("API_KEY", "profile-secret")])
        );
        assert_eq!(
            plugin_values(&sb.state, &global, "demo")
                .unwrap()
                .get("API_KEY")
                .map(String::as_str),
            Some("global-secret")
        );
        assert_eq!(
            plugin_values(&sb.state, &ws_a, "demo")
                .unwrap()
                .get("API_KEY")
                .map(String::as_str),
            Some("ws-a-secret")
        );
        assert_eq!(
            plugin_values(&sb.state, &ws_b, "demo")
                .unwrap()
                .get("API_KEY")
                .map(String::as_str),
            Some("ws-b-secret")
        );
        assert_eq!(
            plugin_names(&sb.state, &global, "demo").unwrap(),
            ["API_KEY", "API_URL"]
        );

        // Clearing an optional secret removes only that key.
        save_plugin(
            &sb.state,
            &global,
            "demo",
            &[
                ("API_KEY".into(), Some(String::new())),
                ("API_URL".into(), None),
            ],
        )
        .unwrap();
        assert_eq!(
            plugin_names(&sb.state, &global, "demo").unwrap(),
            ["API_KEY"]
        );

        // Removing a plugin's secrets deletes only that scope.
        remove_plugin(&sb.state, &ws_a, "demo").unwrap();
        assert!(plugin_names(&sb.state, &ws_a, "demo").unwrap().is_empty());
        assert_eq!(plugin_names(&sb.state, &ws_b, "demo").unwrap(), ["API_KEY"]);
        assert_eq!(
            plugin_names(&sb.state, &global, "demo").unwrap(),
            ["API_KEY"]
        );
        assert_eq!(
            values(&sb.state, "demo").unwrap(),
            vars(&[("API_KEY", "profile-secret")])
        );
    }
}
