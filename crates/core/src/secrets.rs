//! The env store: each profile's variable names in Settings, their values encrypted in
//! `data/secrets` under a key kept in the credential store or the Linux host's data directory.

use std::collections::BTreeMap;
use std::path::Path;

use ring::aead::{Aad, CHACHA20_POLY1305, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use ring::rand::{SecureRandom, SystemRandom};

use crate::base64;
use crate::error::{Error, Result};
use crate::settings::repo_defaults::{self, At};
use crate::state::AppState;

mod places;
pub use places::{
    Environments, Level, Place, environments, open_to_agents, places, set_open_to_agents,
};
pub(crate) use places::{adopt, copy_repo, prune, remove_workspace};

/// Settings' block: profile -> its variables' names.
pub const BLOCK: &str = "envProfiles";
const KEY: &str = "env-store-key";
const FILE: &str = "secrets";
#[cfg(target_os = "linux")]
const HOST_KEY: &str = "env-store.key";

type Vars = BTreeMap<String, String>;
type Values = BTreeMap<String, Vars>;
pub type Profiles = BTreeMap<String, Vec<String>>;

/// Each profile's variable names.
pub fn profiles(state: &AppState) -> Profiles {
    state.get_settings().block(BLOCK).unwrap_or_default()
}

/// `profile`'s variables everywhere with their values, by name.
pub fn values(state: &AppState, profile: &str) -> Result<Vec<(String, String)>> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = Place::Everywhere.values(&state.get_settings(), &read(state)?);
    let values = all.remove(profile).ok_or_else(|| missing(profile))?;
    Ok(values.into_iter().collect())
}

fn missing(profile: &str) -> Error {
    Error::Other(format!("No env profile \"{profile}\"."))
}

/// Sets `profile` everywhere to `vars`.
pub fn save(state: &AppState, profile: &str, vars: &[(String, String)]) -> Result<()> {
    save_in(state, &Place::Everywhere, profile, vars, false)
}

/// Sets `profile` at `place` to `vars`; an empty value keeps the one stored under that name. A
/// `new` one replaces none.
pub fn save_in(
    state: &AppState,
    place: &Place,
    profile: &str,
    vars: &[(String, String)],
    new: bool,
) -> Result<()> {
    check_vars(vars)?;
    if vars.is_empty() {
        return Err(Error::Other(format!("{profile} needs a variable.")));
    }
    edit(state, place, profile, |old| {
        if new && old.is_some() {
            return Err(Error::Other(format!("{profile} is there already.")));
        }
        merged(old.as_ref(), vars)
    })
}

/// Saves `vars` over those that had the names `was`; one added since stays.
pub fn save_over(
    state: &AppState,
    place: &Place,
    profile: &str,
    vars: &[(String, String)],
    was: &[String],
) -> Result<()> {
    check_vars(vars)?;
    edit(state, place, profile, |old| {
        let mut values = merged(old.as_ref(), vars)?;
        for (name, value) in old.into_iter().flatten() {
            if !was.contains(&name) {
                values.entry(name).or_insert(value);
            }
        }
        Ok(values)
    })
}

/// Sets some variables of `profile` at `place` and takes out others; without any left it goes.
pub fn change(
    state: &AppState,
    place: &Place,
    profile: &str,
    set: &[(String, String)],
    unset: &[String],
) -> Result<()> {
    check_vars(set)?;
    edit(state, place, profile, |old| {
        let mut values = old.unwrap_or_default();
        for name in unset {
            let gone = values.remove(name);
            gone.ok_or_else(|| Error::Other(format!("{profile} has no {name} there.")))?;
        }
        values.extend(set.iter().cloned());
        Ok(values)
    })
}

pub fn remove(state: &AppState, place: &Place, profile: &str) -> Result<()> {
    edit(state, place, profile, |old| {
        old.map(|_| Vars::new()).ok_or_else(|| missing(profile))
    })
}

/// Gives `profile` at `place` what `change` makes of its values; without any it goes.
fn edit(
    state: &AppState,
    place: &Place,
    profile: &str,
    change: impl FnOnce(Option<Vars>) -> Result<Vars>,
) -> Result<()> {
    check_profile(profile)?;
    let settings = crate::settings::lock(state)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let all = read_to_change(state)?;
    let key = place.key(profile);
    let with = |vars: &Vars| {
        let mut all = all.clone();
        match vars.is_empty() {
            true => all.remove(&key),
            false => all.insert(key.clone(), vars.clone()),
        };
        all
    };
    let (mut stored, mut wanted) = (all.clone(), all.clone());
    let mut removed = Vec::new();
    let saved = settings.update(|s| {
        let old = place.values(s, &all).remove(profile);
        let values = change(old.clone())?;
        removed = old
            .iter()
            .flat_map(|m| m.keys())
            .filter(|name| !values.contains_key(*name))
            .cloned()
            .collect();
        wanted = with(&values);
        place.name(s, profile, values.keys().cloned().collect())?;
        // What goes stays until Settings are saved, so no name is ever without its value.
        let mut both = old.unwrap_or_default();
        both.extend(values);
        if with(&both) != all {
            write(state, &with(&both))?;
            stored = with(&both);
        }
        Ok(())
    });
    let last = if saved.is_ok() { wanted } else { all.clone() };
    if stored != last {
        write(state, &last)?;
    }
    if saved.is_ok() && !removed.is_empty() {
        places::drop_allowed(state, place, profile, &removed);
    }
    saved.map(drop)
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
    for (at, (name, value)) in vars.iter().enumerate() {
        check_var_name(name)?;
        if vars[..at].iter().any(|(other, _)| other == name) {
            return Err(Error::Other(format!("{name} is there twice.")));
        }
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
        let mut all = read_to_change(state)?;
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
    let mut all = read_to_change(state)?;
    if all.remove(&key).is_some() {
        write(state, &all)?;
    }
    Ok(())
}

/// The key of what the plugin that made the checkout at `canonical` gave it.
fn checkout_key(canonical: &Path) -> Result<String> {
    let path = canonical
        .to_str()
        .ok_or_else(|| Error::Other("The checkout path is not UTF-8".into()))?;
    Ok(format!("tree:{}:{path}:", path.len()))
}

/// What the checkout `at` gets, the nearest last, with the names that Settings have.
fn layers(state: &AppState, at: At) -> Result<Vec<(Level, Profiles, Values)>> {
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let (settings, all) = (state.get_settings(), read(state)?);
    let places = match repo_defaults::place(&settings, at) {
        // Another workspace than the one that asks gives nothing.
        Some((ws, repo)) if at.workspace.is_none_or(|of| of.is_empty() || of == ws) => {
            places(&settings, &ws, Some(&repo))
        }
        _ => vec![Place::Everywhere],
    };
    let mut found: Vec<_> = (places.iter())
        .map(|p| (p.level(), p.names(&settings), p.values(&settings, &all)))
        .collect();
    // Only a worktree has values from a plugin; those of a main checkout are from 0.11.3.
    if at.path.join(".git").is_file()
        && let Ok(path) = at.path.canonicalize()
    {
        let of = checkout_key(&path)?;
        let own = all
            .iter()
            .filter_map(|(k, vars)| Some((k.strip_prefix(&of)?.to_owned(), vars.clone())));
        found.push((Level::Checkout, Profiles::new(), own.collect()));
    }
    Ok(found)
}

/// The environments of the checkout `at`, also those of the plugin that made it.
pub fn listed<'a>(state: &AppState, at: impl Into<At<'a>>) -> Result<Environments> {
    let mut found = Environments::new();
    for (level, _, layer) in layers(state, at.into())? {
        for (profile, vars) in layer {
            let vars = vars.into_keys().map(|name| (name, level));
            found.entry(profile).or_default().extend(vars);
        }
    }
    Ok(found)
}

/// `vars` of the checkout at `path`, from the plugin that made it.
pub(crate) fn save_checkout(
    state: &AppState,
    path: &Path,
    profile: &str,
    vars: Vars,
) -> Result<()> {
    check_profile(profile)?;
    check_vars(&vars.clone().into_iter().collect::<Vec<_>>())?;
    let key = checkout_key(&path.canonicalize()?)? + profile;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read_to_change(state)?;
    all.insert(key, vars);
    write(state, &all)
}

/// `vars` as they are saved over `old`: an empty value keeps the one it has.
fn merged(old: Option<&Vars>, vars: &[(String, String)]) -> Result<Vars> {
    let mut values = Vars::new();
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

pub(crate) fn clear_worktree(state: &AppState, canonical: &Path) -> Result<()> {
    let key = checkout_key(canonical)?;
    let lock = state.locks.get(&state.data_dir.join(FILE));
    let _guard = lock.lock().unwrap();
    let mut all = read_to_change(state)?;
    let len = all.len();
    all.retain(|k, _| !k.starts_with(&key));
    if all.len() != len {
        write(state, &all)?;
    }
    Ok(())
}

pub fn values_for<'a>(
    state: &AppState,
    profile: &str,
    at: impl Into<At<'a>>,
) -> Result<Vec<(String, String)>> {
    check_profile(profile)?;
    let layers = layers(state, at.into())?.into_iter();
    let (names, found): (Vec<_>, Vec<_>) = layers
        .filter_map(|(_, mut names, mut l)| Some((names.remove(profile), l.remove(profile)?)))
        .unzip();
    if found.is_empty() {
        return Err(missing(profile));
    }
    let values: Vars = found.into_iter().flatten().collect();
    let mut names = names.into_iter().flatten().flatten();
    if let Some(name) = names.find(|name| !values.contains_key(name)) {
        return Err(Error::Other(format!(
            "{name} of {profile} has no value. Set it again in Settings › Environments."
        )));
    }
    Ok(values.into_iter().collect())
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
    crate::store::flush(tmp.as_file())?;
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

/// What a change begins with: nothing once the key is gone for good, and the old store is put aside.
fn read_to_change(state: &AppState) -> Result<Values> {
    let file = state.data_dir.join(FILE);
    if !file.exists() || !key_is_gone(state) {
        return read(state);
    }
    let says = format!(
        "{} Set the values of your environments and plugins again.",
        missing_key()
    );
    state.set_aside(&file, says)?;
    Ok(Values::new())
}

fn key_is_gone(state: &AppState) -> bool {
    #[cfg(target_os = "linux")]
    if !std::fs::symlink_metadata(state.data_dir.join(HOST_KEY))
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return false;
    }
    state.tokens.is_gone(KEY)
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
mod tests;
