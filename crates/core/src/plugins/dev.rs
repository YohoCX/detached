use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::schema::SettingValue;
use super::{
    Loaded, MAX, Manifest, Plugin, Scope, State, consent_files, log, manifest, mcp, other, root,
};
use crate::error::Result;
use crate::state::{AppState, Cancel};
use crate::store;

#[derive(Default)]
pub(crate) struct DevRegistry(pub(super) Mutex<BTreeMap<(Scope, String), DevEntry>>);

#[derive(Clone)]
pub(super) struct DevEntry {
    pub(super) dir: PathBuf,
    pub(super) on: bool,
    has_tracker: bool,
    hash: String,
    error: Option<String>,
    pub(super) settings: BTreeMap<String, SettingValue>,
}

impl DevRegistry {
    pub(super) fn get(&self, scope: &Scope, id: &str) -> Option<DevEntry> {
        self.0
            .lock()
            .unwrap()
            .get(&(scope.clone(), id.to_owned()))
            .cloned()
    }

    pub(super) fn contains(&self, scope: &Scope, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .contains_key(&(scope.clone(), id.to_owned()))
    }

    pub(super) fn set_on(&self, scope: &Scope, id: &str, on: bool) -> bool {
        let mut map = self.0.lock().unwrap();
        if let Some(entry) = map.get_mut(&(scope.clone(), id.to_owned())) {
            entry.on = on;
            true
        } else {
            false
        }
    }

    pub(super) fn set_setting(
        &self,
        scope: &Scope,
        id: &str,
        key: String,
        value: SettingValue,
    ) -> bool {
        let mut map = self.0.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(&(scope.clone(), id.to_owned())) {
            entry.settings.insert(key, value);
            true
        } else {
            false
        }
    }

    pub(super) fn remove(&self, scope: &Scope, id: &str) -> bool {
        self.0
            .lock()
            .unwrap()
            .remove(&(scope.clone(), id.to_owned()))
            .is_some()
    }
}

/// Links a local plugin folder in memory only (not copied, never persisted, active immediately).
pub fn add_dev(state: &AppState, from: &Path, scope: &Scope) -> Result<Plugin> {
    let root = root(state, scope)?;
    let from = crate::os::canonical(from)?;
    let (files, links) = store::read_source(&from, MAX)?;
    let m = manifest(&files, &links)?;
    let hash = store::hash(&files, &links);
    let (skills, playbooks) = consent_files(&files, &links);
    if root.join(&m.id).try_exists()? {
        return Err(other(format!("{} is already installed", m.id)));
    }
    let key = (scope.clone(), m.id.clone());
    {
        let mut map = state.plugin_dev.0.lock().unwrap();
        if let Some(existing) = map.get(&key)
            && existing.dir != from
        {
            return Err(other(format!(
                "{} is already linked from {}",
                m.id,
                existing.dir.display()
            )));
        }
        map.insert(
            key,
            DevEntry {
                dir: from.clone(),
                on: true,
                has_tracker: m.tracker.is_some(),
                hash: hash.clone(),
                error: None,
                settings: BTreeMap::new(),
            },
        );
    }
    state.plugin_mcp.stop(scope, &m.id);
    mcp::clear_cache(state, scope, &m.id);
    log::line(
        state,
        scope,
        &m.id,
        &format!("dev linked {}", from.display()),
        &[],
    );
    Ok(Plugin {
        manifest: m,
        scope: scope.clone(),
        dir: from,
        hash,
        state: State::On,
        shadowed: false,
        git: None,
        dev: true,
        from_catalog: false,
        has_source: false,
        settings: BTreeMap::new(),
        skills,
        playbooks,
    })
}

/// Whether any enabled dev plugin in `workspace` (or global) provides a tracker.
pub fn has_dev_tracker(state: &AppState, workspace: Option<&str>) -> bool {
    let in_scope = |scope: &Scope| match scope {
        Scope::Global => true,
        Scope::Workspace(w) => workspace == Some(w.as_str()),
    };
    state
        .plugin_dev
        .0
        .lock()
        .unwrap()
        .iter()
        .any(|((scope, _), e)| e.on && e.has_tracker && in_scope(scope))
}

/// Canonical directory paths of all currently linked dev plugins.
pub fn dev_dirs(state: &AppState) -> BTreeSet<String> {
    state
        .plugin_dev
        .0
        .lock()
        .unwrap()
        .values()
        .map(|entry| entry.dir.display().to_string())
        .collect()
}

/// Reloads dev plugins in `changed_dirs`, restarting any running MCP server whose files changed.
pub fn reload_dev(state: &AppState, changed_dirs: &BTreeSet<String>) -> bool {
    let targets: Vec<_> = {
        let map = state.plugin_dev.0.lock().unwrap();
        map.iter()
            .filter(|(_, entry)| changed_dirs.contains(&entry.dir.display().to_string()))
            .map(|((scope, id), entry)| (scope.clone(), id.clone(), entry.clone()))
            .collect()
    };
    let mut changed = false;
    for (scope, id, prev) in targets {
        let loaded = load_dev(&prev.dir, &id);
        let (new_hash, new_err) = match &loaded {
            Ok(l) => (l.hash.clone(), None),
            Err(e) => (String::new(), Some(e.to_string())),
        };
        if new_hash == prev.hash && new_err == prev.error {
            continue;
        }
        {
            let mut map = state.plugin_dev.0.lock().unwrap();
            let Some(entry) = map.get_mut(&(scope.clone(), id.clone())) else {
                continue;
            };
            if entry.dir != prev.dir {
                continue;
            }
            entry.has_tracker = loaded.as_ref().is_ok_and(|l| l.manifest.tracker.is_some());
            entry.hash = new_hash.clone();
            entry.error = new_err;
        }
        changed = true;
        let was_running = state.plugin_mcp.is_running(&scope, &id);
        state.plugin_rpc.stop(&scope, &id);
        state.plugin_mcp.stop(&scope, &id);
        mcp::clear_cache(state, &scope, &id);
        match loaded {
            Ok(loaded) => {
                let m = loaded.manifest;
                log::line(state, &scope, &id, &format!("dev reload: {}", m.name), &[]);
                if was_running && prev.on && m.mcp.is_some() {
                    let plugin = Plugin {
                        manifest: m,
                        scope: scope.clone(),
                        dir: prev.dir,
                        hash: loaded.hash,
                        state: State::On,
                        shadowed: false,
                        git: None,
                        dev: true,
                        from_catalog: false,
                        has_source: false,
                        settings: prev.settings,
                        skills: loaded.skills,
                        playbooks: loaded.playbooks,
                    };
                    match mcp::test(state, &plugin, &Cancel::default()) {
                        Ok(tools) => log::line(
                            state,
                            &scope,
                            &id,
                            &format!("dev restarted MCP server ({} tools)", tools.len()),
                            &[],
                        ),
                        Err(e) => {
                            let redact = log::redactions(state, &scope, &id);
                            log::failed(
                                state,
                                &scope,
                                &id,
                                &format!("dev MCP restart error: {e}"),
                                &redact,
                            );
                        }
                    }
                }
            }
            Err(e) => {
                log::failed(state, &scope, &id, &format!("dev reload error: {e}"), &[]);
            }
        }
    }
    changed
}

pub(super) fn dev_plugin(scope: &Scope, id: &str, entry: &DevEntry) -> Plugin {
    let (manifest, hash, state, skills, playbooks) = match load_dev(&entry.dir, id) {
        Ok(l) => {
            let state = if entry.on { State::On } else { State::Off };
            (l.manifest, l.hash, state, l.skills, l.playbooks)
        }
        Err(e) => (
            Manifest {
                id: id.into(),
                ..Default::default()
            },
            String::new(),
            State::Broken(e.to_string()),
            Vec::new(),
            Vec::new(),
        ),
    };
    Plugin {
        manifest,
        scope: scope.clone(),
        dir: entry.dir.clone(),
        hash,
        state,
        shadowed: false,
        git: None,
        dev: true,
        from_catalog: false,
        has_source: false,
        settings: entry.settings.clone(),
        skills,
        playbooks,
    }
}

pub(super) fn load_dev(dir: &Path, expected_id: &str) -> Result<Loaded> {
    let (files, links) = store::read_source(dir, MAX)?;
    let m = manifest(&files, &links)?;
    if m.id != expected_id {
        return Err(other(format!(
            "plugin.toml id changed from {expected_id} to {}",
            m.id
        )));
    }
    let (skills, playbooks) = consent_files(&files, &links);
    Ok(Loaded {
        manifest: m,
        hash: store::hash(&files, &links),
        consent: false,
        skills,
        playbooks,
    })
}
