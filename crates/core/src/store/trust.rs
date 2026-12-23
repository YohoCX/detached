use std::collections::BTreeMap;
use std::path::Path;

use crate::error::Result;
use crate::state::AppState;

pub(crate) const TRUST: &str = "storeTrust";

pub fn accepted_items(settings: &crate::settings::Settings) -> BTreeMap<String, String> {
    settings.block(TRUST).unwrap_or_default()
}

pub(super) fn accepted(state: &AppState, path: &Path, hash: &str) -> bool {
    accepted_items(&state.get_settings())
        .get(path.to_string_lossy().as_ref())
        .is_some_and(|h| h == hash)
}

pub(crate) fn remember(state: &AppState, path: &Path, hash: &str) -> Result<()> {
    let settings = state.get_settings();
    if settings.other.contains_key(TRUST)
        && settings.block::<BTreeMap<String, String>>(TRUST).is_none()
    {
        return Ok(());
    }
    accept_hash(state, path, hash)
}

pub(super) fn accept_hash(state: &AppState, path: &Path, hash: &str) -> Result<()> {
    state
        .change_block(TRUST, |all: &mut BTreeMap<String, String>| {
            all.insert(path.to_string_lossy().into(), hash.into());
        })
        .map(drop)
}

pub fn revoke(state: &AppState, path: &str) -> Result<()> {
    state
        .change_block(TRUST, |all: &mut BTreeMap<String, String>| {
            all.remove(path);
        })
        .map(drop)
}
