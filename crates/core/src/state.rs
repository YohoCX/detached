use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock, TryLockError};

use crate::accounts::store::{SystemStore, TokenStore};
use crate::env::Env;
use crate::error::Result;
use crate::settings::Settings;
use crate::{forge, search::quick};

pub struct AppState {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub(crate) settings: Mutex<Settings>,
    pub(crate) revision: AtomicU64,
    pub(crate) pending_chat_owners: Mutex<BTreeMap<String, crate::chat_index::Entry>>,
    pub env: RwLock<Env>,
    pub ops: Ops,
    pub locks: RepoLocks,
    pub(crate) sync_locks: RepoLocks,
    pub(crate) snapshot_locks: RepoLocks,
    pub(crate) session_ops: Mutex<HashMap<(PathBuf, PathBuf), Arc<Mutex<()>>>>,
    pub tokens: Arc<dyn TokenStore>,
    #[cfg(target_os = "linux")]
    pub(crate) host_env_key: bool,
    pub(crate) quick: quick::Cache,
    pub(crate) forge: Arc<forge::Cache>,
    pub(crate) plugin_rpc: Arc<crate::plugins::rpc::Pool>,
    pub(crate) usage: crate::usage::Cache,
    /// Serializes read-modify-write of `accounts.json`.
    pub(crate) accounts_lock: Mutex<()>,
    pub(crate) limits_lock: Mutex<()>,
    pub(crate) sandbox_probe: Mutex<()>,
    pub(crate) plugin_mcp: crate::plugins::mcp::Pool,
    pub(crate) plugin_dev: crate::plugins::DevRegistry,
    pub(crate) plugin_logs: crate::plugins::log::Locks,
}

impl AppState {
    pub fn new(
        config_dir: PathBuf,
        settings: Settings,
        env: Env,
        tokens: Arc<dyn TokenStore>,
    ) -> AppState {
        let storage = crate::store::Tiers::overrides(|key| {
            if key == "DETACHED_CONFIG_DIR" {
                return Some(config_dir.clone());
            }
            env.vars
                .iter()
                .find(|(k, _)| k == key)
                .map(|(_, v)| v.into())
        });
        AppState {
            data_dir: storage.data,
            cache_dir: storage.cache,
            config_dir,
            settings: Mutex::new(settings),
            revision: Default::default(),
            pending_chat_owners: Default::default(),
            env: RwLock::new(env),
            ops: Default::default(),
            locks: Default::default(),
            sync_locks: Default::default(),
            snapshot_locks: Default::default(),
            session_ops: Default::default(),
            tokens,
            #[cfg(target_os = "linux")]
            host_env_key: false,
            quick: Default::default(),
            forge: Default::default(),
            plugin_rpc: Default::default(),
            usage: Default::default(),
            accounts_lock: Default::default(),
            limits_lock: Default::default(),
            sandbox_probe: Default::default(),
            plugin_mcp: Default::default(),
            plugin_dev: Default::default(),
            plugin_logs: Default::default(),
        }
    }

    /// The app's state from its config dir, the login shell's PATH and the system's token store.
    pub fn boot() -> Result<AppState> {
        let storage = crate::store::Tiers::detect()?;
        let config_dir = storage.config.clone();
        let settings = Settings::load(&config_dir);
        let (env, _) = Env::detect(settings.git_path.as_deref());
        let tokens = Arc::new(SystemStore::default());
        let mut state = AppState::new(config_dir, settings, env, tokens);
        state.data_dir = storage.data;
        state.cache_dir = storage.cache;
        // A failed move is retried at the next boot.
        _ = crate::council::migrate::run(&state);
        _ = crate::proc::agent_temp::reap(&state.data_dir);
        Ok(state)
    }

    pub fn env(&self) -> Env {
        self.env.read().unwrap().clone()
    }

    #[cfg(target_os = "linux")]
    pub fn use_host_env_key(&mut self) {
        self.host_env_key = true;
    }

    pub fn set_display(&self, display: Option<crate::owner::DisplayEnv>) {
        self.env.write().unwrap().display = display;
    }

    pub fn stop_plugin_mcp(&self) {
        self.plugin_mcp.stop_all();
    }

    pub fn stop_plugins(&self) {
        self.plugin_mcp.stop_all();
        self.plugin_rpc.stop_all();
    }

    /// Runs `f` as the operation `id`, which `ops.cancel(id)` cancels meanwhile.
    pub fn op<T>(&self, id: u64, f: impl FnOnce(&Cancel) -> T) -> T {
        let cancel = self.ops.start(id);
        let r = f(&cancel);
        self.ops.finish(id);
        r
    }

    pub(crate) fn session_op_lock(&self, manifest: &Path, repo: &Path) -> Arc<Mutex<()>> {
        let key = (crate::os::real(manifest), crate::os::real(repo));
        let mut map = self.session_ops.lock().unwrap();
        if map.len() > REPO_LOCKS_PRUNE_AT {
            map.retain(|k, lock| k == &key || Arc::strong_count(lock) > 1);
        }
        map.entry(key).or_default().clone()
    }

    pub(crate) fn session_op_busy(&self, manifest: &Path, repo: &Path) -> bool {
        let key = (crate::os::real(manifest), crate::os::real(repo));
        let map = self.session_ops.lock().unwrap();
        map.get(&key)
            .is_some_and(|lock| matches!(lock.try_lock(), Err(TryLockError::WouldBlock)))
    }
}

pub type Cancel = Arc<AtomicBool>;

/// Cancellable operations by op id.
#[derive(Default)]
pub struct Ops {
    last: AtomicU64,
    flags: Mutex<HashMap<u64, Cancel>>,
}

impl Ops {
    /// A new id, registered now so a cancel before the op starts still counts.
    pub fn id(&self) -> u64 {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        self.flags.lock().unwrap().insert(id, Cancel::default());
        id
    }

    pub fn start(&self, id: u64) -> Cancel {
        self.flags.lock().unwrap().entry(id).or_default().clone()
    }

    pub fn cancel(&self, id: u64) {
        if let Some(c) = self.flags.lock().unwrap().get(&id) {
            c.store(true, Ordering::SeqCst);
        }
    }

    pub fn finish(&self, id: u64) {
        self.flags.lock().unwrap().remove(&id);
    }
}

const REPO_LOCKS_PRUNE_AT: usize = 256;

/// One mutex per repo, serializing mutating git operations; keyed on the canonical path.
#[derive(Default)]
pub struct RepoLocks(Mutex<HashMap<PathBuf, Arc<Mutex<()>>>>);

impl RepoLocks {
    pub fn get(&self, repo: &Path) -> Arc<Mutex<()>> {
        let key = crate::os::canonical(repo).unwrap_or_else(|_| repo.to_path_buf());
        let mut map = self.0.lock().unwrap();
        if map.len() > REPO_LOCKS_PRUNE_AT {
            map.retain(|k, lock| k == &key || Arc::strong_count(lock) > 1);
        }
        map.entry(key).or_default().clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn a_symlinked_spelling_shares_the_lock() {
        let dir = tempfile::tempdir().unwrap();
        let real = dir.path().join("real");
        std::fs::create_dir(&real).unwrap();
        let link = dir.path().join("link");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        let locks = RepoLocks::default();
        assert!(Arc::ptr_eq(&locks.get(&real), &locks.get(&link)));
        assert!(Arc::ptr_eq(
            &locks.get(&real),
            &locks.get(&real.join("../real"))
        ));
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        assert!(!Arc::ptr_eq(&locks.get(&a), &locks.get(&b)));
    }

    #[test]
    fn a_cancel_before_the_op_starts_is_kept() {
        let ops = Ops::default();
        let (a, b) = (ops.id(), ops.id());
        assert_ne!(a, b);
        ops.cancel(a);
        assert!(ops.start(a).load(Ordering::SeqCst));
        assert!(!ops.start(b).load(Ordering::SeqCst));
        ops.finish(a);
        assert!(
            !ops.start(a).load(Ordering::SeqCst),
            "a finished id starts afresh"
        );
    }

    #[test]
    fn repo_locks_prune_uncontended_entries_past_cap() {
        let dir = tempfile::tempdir().unwrap();
        let locks = RepoLocks::default();
        let held_path = dir.path().join("held");
        let held = locks.get(&held_path);
        for i in 0..(REPO_LOCKS_PRUNE_AT + 16) {
            let _ = locks.get(&dir.path().join(format!("ephemeral-{i}")));
        }
        assert!(locks.0.lock().unwrap().len() <= REPO_LOCKS_PRUNE_AT);
        assert!(Arc::ptr_eq(&held, &locks.get(&held_path)));
    }
}
