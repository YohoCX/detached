use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock, TryLockError};
use std::time::{Instant, SystemTime};

use crate::accounts::store::{SystemStore, TokenStore};
use crate::adapters::{self, Provider, Version};
use crate::env::Env;
use crate::error::{Error, Result};
use crate::settings::{FileProblem, Settings};
use crate::{forge, search::quick};

type OpLock = Arc<Mutex<()>>;
type Leaving = Box<dyn Fn(&Path) + Send + Sync>;

pub struct AppState {
    pub config_dir: PathBuf,
    pub data_dir: PathBuf,
    pub cache_dir: PathBuf,
    pub(crate) settings: Mutex<Settings>,
    pub(crate) revision: AtomicU64,
    pub(crate) set_aside: Mutex<Vec<FileProblem>>,
    pub(crate) pending_chat_owners: Mutex<BTreeMap<String, crate::chat_index::Entry>>,
    pub env: RwLock<Env>,
    /// True once `env` holds the final environment; `boot()` starts false until detection finishes.
    env_wait: (Mutex<bool>, Condvar),
    cli_versions: CliVersions,
    pub ops: Ops,
    pub locks: RepoLocks,
    pub(crate) sync_locks: RepoLocks,
    pub(crate) snapshot_locks: RepoLocks,
    pub(crate) session_ops: Mutex<HashMap<(PathBuf, PathBuf), OpLock>>,
    pub tokens: Arc<dyn TokenStore>,
    #[cfg(target_os = "linux")]
    pub(crate) host_env_key: bool,
    pub(crate) quick: quick::Cache,
    pub(crate) forge: Arc<forge::Cache>,
    pub(crate) jira_cache: crate::jira::Cache,
    pub(crate) plugin_rpc: Arc<crate::plugins::rpc::Pool>,
    pub(crate) usage: crate::usage::Cache,
    /// Serializes read-modify-write of `accounts.json`.
    pub(crate) accounts_lock: Mutex<()>,
    pub(crate) limits_lock: Mutex<()>,
    pub(crate) sandbox_probe: Mutex<()>,
    pub(crate) plugin_mcp: crate::plugins::mcp::Pool,
    pub(crate) plugin_dev: crate::plugins::DevRegistry,
    pub(crate) plugin_logs: crate::plugins::log::Locks,
    pub plugin_files: crate::plugins::host::FilesState,
    leaving: RwLock<Option<Leaving>>,
    /// Each running script of a worktree holds it for reading.
    pub(crate) scripts: RwLock<()>,
    pub(crate) closing: AtomicBool,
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
            set_aside: Default::default(),
            pending_chat_owners: Default::default(),
            env: RwLock::new(env),
            env_wait: (Mutex::new(true), Condvar::new()),
            cli_versions: CliVersions::default(),
            ops: Default::default(),
            locks: Default::default(),
            sync_locks: Default::default(),
            snapshot_locks: Default::default(),
            session_ops: Default::default(),
            scripts: Default::default(),
            closing: Default::default(),
            tokens,
            #[cfg(target_os = "linux")]
            host_env_key: false,
            quick: Default::default(),
            forge: Default::default(),
            jira_cache: Default::default(),
            plugin_rpc: Default::default(),
            usage: Default::default(),
            accounts_lock: Default::default(),
            limits_lock: Default::default(),
            sandbox_probe: Default::default(),
            plugin_mcp: Default::default(),
            plugin_dev: Default::default(),
            plugin_logs: Default::default(),
            plugin_files: Default::default(),
            leaving: Default::default(),
        }
    }

    /// `f` frees a folder right before it is removed.
    pub fn on_leaving(&self, f: impl Fn(&Path) + Send + Sync + 'static) {
        *self.leaving.write().unwrap() = Some(Box::new(f));
    }

    pub(crate) fn leaving(&self, folder: &Path) {
        if let Some(f) = &*self.leaving.read().unwrap() {
            f(folder);
        }
    }

    /// The app's state on the process env; login-shell detection and startup chores run after boot.
    pub fn boot() -> Result<AppState> {
        let storage = crate::store::Tiers::detect()?;
        let config_dir = storage.config.clone();
        let settings = Settings::load(&config_dir);
        let env = Env::from_process(settings.git_path.as_deref());
        let tokens = Arc::new(SystemStore::default());
        let mut state = AppState::new(config_dir, settings, env, tokens);
        state.data_dir = storage.data;
        state.cache_dir = storage.cache;
        state.defer_env();
        Ok(state)
    }

    /// Waits for deferred login-shell env detection when pending, then returns the live env.
    pub fn env(&self) -> Env {
        let mut ready = self.env_wait.0.lock().unwrap();
        while !*ready {
            ready = self.env_wait.1.wait(ready).unwrap();
        }
        drop(ready);
        self.env.read().unwrap().clone()
    }

    /// Immediate snapshot of `env` without waiting for login-shell detection.
    pub fn env_now(&self) -> Env {
        self.env.read().unwrap().clone()
    }

    /// Home folder for this state, honouring a sandbox's `HOME` override before the OS default.
    pub fn home_dir(&self) -> Option<PathBuf> {
        self.env_now()
            .vars
            .into_iter()
            .find_map(|(k, v)| (k == "HOME").then(|| PathBuf::from(v)))
            .or_else(crate::os::home_dir)
    }

    /// Attached display variables, without waiting for login-shell detection.
    pub fn display(&self) -> Option<crate::owner::DisplayEnv> {
        self.env.read().unwrap().display.clone()
    }

    pub fn env_pending(&self) -> bool {
        !*self.env_wait.0.lock().unwrap()
    }

    pub fn defer_env(&self) {
        *self.env_wait.0.lock().unwrap() = false;
    }

    /// Applies the detected login-shell env unless a newer env was already installed.
    pub fn apply_env(&self, mut detected: Env) {
        let mut ready = self.env_wait.0.lock().unwrap();
        if !*ready {
            let mut live = self.env.write().unwrap();
            detected.display = live.display.take();
            detected.vars = std::mem::take(&mut live.vars);
            *live = detected;
            *ready = true;
            self.env_wait.1.notify_all();
        }
    }

    /// Unblocks any `env()` waiters if deferred detection stops without an env.
    pub fn finish_env_wait(&self) {
        let mut ready = self.env_wait.0.lock().unwrap();
        if !*ready {
            *ready = true;
            self.env_wait.1.notify_all();
        }
    }

    pub(crate) fn replace_env(&self, mut env: Env) -> Env {
        let mut ready = self.env_wait.0.lock().unwrap();
        let mut live = self.env.write().unwrap();
        env.display = live.display.take();
        env.vars = std::mem::take(&mut live.vars);
        *live = env.clone();
        *ready = true;
        self.env_wait.1.notify_all();
        env
    }

    /// Runs startup migrations and abandoned scratch cleanup; reports whether `keymap.json` changed.
    pub fn run_startup_chores(&self) -> bool {
        // A failed move is retried at the next boot.
        let _ = crate::council::migrate::run(self);
        let _ = crate::settings::upgrade(self);
        let _ = self.assign_ids();
        let _ = crate::settings::repo_defaults::upgrade(self);
        let _ = crate::secrets::adopt(self);
        let keymap_changed = crate::settings::move_chords(self).unwrap_or(false);
        let _ = crate::proc::agent_temp::reap(&self.data_dir);
        crate::update::clean_stale(&self.cache_dir);
        keymap_changed
    }

    /// Probes `exe --version`, coalescing concurrent probes and reusing a cached match when `!fresh`.
    pub fn cli_version(
        &self,
        provider: &'static Provider,
        exe: &Path,
        env: &Env,
        deadline: Option<Instant>,
        fresh: bool,
    ) -> Result<Version> {
        let resolved = adapters::resolve_command(exe, env);
        self.cli_versions
            .get(provider, resolved.stamp_path(), deadline, fresh, || {
                adapters::cli_version_until(provider, exe, env, deadline)
            })
    }

    #[cfg(target_os = "linux")]
    pub fn use_host_env_key(&mut self) {
        self.host_env_key = true;
    }

    pub fn set_display(&self, display: Option<crate::owner::DisplayEnv>) {
        self.env.write().unwrap().display = display;
    }

    pub fn stop_plugins(&self) {
        self.plugin_mcp.stop_all();
        self.plugin_rpc.stop_all();
    }

    /// Stops the scripts of worktrees, which would outlive the app, and waits until they ended.
    pub fn stop_scripts(&self) {
        self.closing.store(true, Ordering::SeqCst);
        drop(self.scripts.write());
    }

    /// Runs `f` as the operation `id`, which `ops.cancel(id)` cancels meanwhile.
    pub fn op<T>(&self, id: u64, f: impl FnOnce(&Cancel) -> T) -> T {
        let guard = self.ops.guard(id);
        f(guard.cancel())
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

const OPS_PRUNE_AT: usize = 256;

/// Cancellable operations by op id.
#[derive(Default)]
pub struct Ops {
    last: AtomicU64,
    flags: Mutex<HashMap<u64, Cancel>>,
}

/// Removes an op's cancel flag when dropped so early returns and unwinds never leak it.
pub struct OpGuard<'a> {
    ops: &'a Ops,
    id: u64,
    cancel: Cancel,
}

impl OpGuard<'_> {
    pub fn cancel(&self) -> &Cancel {
        &self.cancel
    }
}

impl Drop for OpGuard<'_> {
    fn drop(&mut self) {
        self.ops.finish(self.id);
    }
}

impl Ops {
    /// A new id, registered now so a cancel before the op starts still counts.
    pub fn id(&self) -> u64 {
        let id = self.last.fetch_add(1, Ordering::Relaxed) + 1;
        let mut flags = self.flags.lock().unwrap_or_else(|e| e.into_inner());
        if flags.len() >= OPS_PRUNE_AT {
            let keep_from = id.saturating_sub(OPS_PRUNE_AT as u64);
            flags.retain(|&k, c| k > keep_from || Arc::strong_count(c) > 1);
        }
        flags.insert(id, Cancel::default());
        id
    }

    pub fn start(&self, id: u64) -> Cancel {
        self.flags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(id)
            .or_default()
            .clone()
    }

    pub fn guard(&self, id: u64) -> OpGuard<'_> {
        OpGuard {
            ops: self,
            id,
            cancel: self.start(id),
        }
    }

    pub fn cancel(&self, id: u64) {
        if let Some(c) = self
            .flags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
        {
            c.store(true, Ordering::SeqCst);
        }
    }

    #[cfg(any(test, feature = "testutil"))]
    pub fn idle(&self) -> bool {
        let flags = self.flags.lock().unwrap_or_else(|e| e.into_inner());
        flags.values().all(|c| Arc::strong_count(c) == 1)
    }

    pub fn finish(&self, id: u64) {
        self.flags
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id);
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

type CliKey = (&'static str, PathBuf);
type FileStamp = (Option<SystemTime>, u64);

#[derive(Default)]
struct CliVersions {
    state: Mutex<CliVersionsState>,
    done: Condvar,
}

#[derive(Default)]
struct CliVersionsState {
    cached: HashMap<CliKey, (Option<FileStamp>, Version)>,
    in_flight: HashSet<CliKey>,
}

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok(), meta.len()))
}

impl CliVersions {
    fn get(
        &self,
        provider: &'static Provider,
        exe: &Path,
        deadline: Option<Instant>,
        fresh: bool,
        probe: impl FnOnce() -> Result<Version>,
    ) -> Result<Version> {
        let key: CliKey = (provider.id, exe.to_path_buf());
        let stamp = file_stamp(exe);
        {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            if !fresh
                && let Some((s, v)) = state.cached.get(&key)
                && *s == stamp
            {
                return Ok(v.clone());
            }
            let mut waited = false;
            while state.in_flight.contains(&key) {
                waited = true;
                state = match deadline {
                    Some(until) => {
                        let left = until.saturating_duration_since(Instant::now());
                        if left.is_zero() {
                            return Err(Error::Other(format!(
                                "{} --version failed: timed out",
                                provider.name
                            )));
                        }
                        self.done
                            .wait_timeout(state, left)
                            .unwrap_or_else(|e| e.into_inner())
                            .0
                    }
                    None => self.done.wait(state).unwrap_or_else(|e| e.into_inner()),
                };
            }
            if waited
                && let Some((s, v)) = state.cached.get(&key)
                && *s == stamp
            {
                return Ok(v.clone());
            }
            if fresh {
                state.cached.remove(&key);
            }
            state.in_flight.insert(key.clone());
        }
        let mut guard = InFlight {
            versions: self,
            key: Some(key),
        };
        let result = probe();
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(key) = guard.key.take() {
            state.in_flight.remove(&key);
            if let Ok(v) = &result {
                state.cached.insert(key, (stamp, v.clone()));
            }
        }
        self.done.notify_all();
        result
    }
}

struct InFlight<'a> {
    versions: &'a CliVersions,
    key: Option<CliKey>,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut state = self
                .versions
                .state
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            state.in_flight.remove(&key);
            self.versions.done.notify_all();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deferred_env_blocks_env_until_applied_and_preserves_display() {
        use std::sync::mpsc;
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let state = Arc::new(AppState::new(
            dir.path().to_path_buf(),
            Settings::default(),
            Env {
                path: "/process/bin".into(),
                vars: vec![("KEEP".into(), "1".into())],
                ..Env::default()
            },
            Arc::new(crate::accounts::store::MemoryStore::default()),
        ));
        state.defer_env();
        assert!(state.env_pending());
        assert_eq!(state.env_now().path, "/process/bin");

        let display = crate::owner::DisplayEnv {
            wayland_display: Some("wayland-0".into()),
            ..Default::default()
        };
        state.set_display(Some(display.clone()));
        assert_eq!(state.display(), Some(display.clone()));

        let (entered_tx, entered_rx) = mpsc::channel();
        let (done_tx, done_rx) = mpsc::channel();
        let waiter = state.clone();
        let handle = std::thread::spawn(move || {
            let _ = entered_tx.send(());
            let env = waiter.env();
            let _ = done_tx.send(env);
        });
        entered_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(done_rx.recv_timeout(Duration::from_millis(20)).is_err());

        state.apply_env(Env {
            path: "/login/bin".into(),
            ..Env::default()
        });
        let got = done_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        handle.join().unwrap();
        assert!(!state.env_pending());
        assert_eq!(got.path, "/login/bin");
        assert_eq!(got.display, Some(display));
        assert_eq!(got.vars, vec![("KEEP".into(), "1".into())]);
    }

    #[test]
    fn cli_versions_coalesces_concurrent_probes_and_caches_until_fresh() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::mpsc;

        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("fake-cli");
        std::fs::write(&bin, "v1").unwrap();
        let cache = Arc::new(CliVersions::default());
        let calls = Arc::new(AtomicUsize::new(0));
        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel();

        let (c1, b1, n1) = (cache.clone(), bin.clone(), calls.clone());
        let t1 = std::thread::spawn(move || {
            c1.get(&adapters::CLAUDE, &b1, None, true, move || {
                n1.fetch_add(1, Ordering::SeqCst);
                let _ = started_tx.send(());
                let _ = go_rx.recv();
                Ok(Version::new(2, 1, 400))
            })
        });
        started_rx.recv().unwrap();

        let (c2, b2, n2) = (cache.clone(), bin.clone(), calls.clone());
        let t2 = std::thread::spawn(move || {
            c2.get(&adapters::CLAUDE, &b2, None, false, move || {
                n2.fetch_add(1, Ordering::SeqCst);
                Ok(Version::new(2, 1, 999))
            })
        });
        go_tx.send(()).unwrap();
        assert_eq!(t1.join().unwrap().unwrap().to_string(), "2.1.400");
        assert_eq!(t2.join().unwrap().unwrap().to_string(), "2.1.400");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let cached = cache
            .get(&adapters::CLAUDE, &bin, None, false, || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Version::new(2, 1, 999))
            })
            .unwrap();
        assert_eq!(cached.to_string(), "2.1.400");
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        let fresh = cache
            .get(&adapters::CLAUDE, &bin, None, true, || {
                calls.fetch_add(1, Ordering::SeqCst);
                Ok(Version::new(2, 1, 401))
            })
            .unwrap();
        assert_eq!(fresh.to_string(), "2.1.401");
        assert_eq!(calls.load(Ordering::SeqCst), 2);
    }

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
    fn op_guard_removes_flag_on_drop_and_unwind() {
        let ops = Ops::default();
        let id = ops.id();
        ops.cancel(id);
        {
            let guard = ops.guard(id);
            assert!(guard.cancel().load(Ordering::SeqCst));
        }
        assert!(!ops.flags.lock().unwrap().contains_key(&id));

        let dir = tempfile::tempdir().unwrap();
        let state = AppState::new(
            dir.path().to_path_buf(),
            Settings::default(),
            Env::default(),
            Arc::new(crate::accounts::store::MemoryStore::default()),
        );
        let panicked = state.ops.id();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            state.op(panicked, |_| panic!("boom"));
        }));
        assert!(result.is_err());
        assert!(!state.ops.flags.lock().unwrap().contains_key(&panicked));
    }

    #[test]
    fn ops_prunes_abandoned_ids_while_keeping_active_and_recent() {
        let ops = Ops::default();
        let active = ops.id();
        let running = ops.start(active);
        let mut latest = active;
        for _ in 0..(OPS_PRUNE_AT + 16) {
            latest = ops.id();
        }
        ops.cancel(latest);
        assert!(ops.flags.lock().unwrap().len() <= OPS_PRUNE_AT + 1);
        assert!(ops.flags.lock().unwrap().contains_key(&active));
        assert!(ops.start(latest).load(Ordering::SeqCst));
        drop(running);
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
