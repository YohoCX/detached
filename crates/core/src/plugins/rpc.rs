//! Blocking line-delimited JSON-RPC 2.0 stdio client and lazy daemon pool for plugins.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::run::with_spec_redacted;
use super::{Cmd, MAX, Plugin, Scope};
use crate::error::{Error, Result};
use crate::proc::{self, Proc};
use crate::state::AppState;

const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_millis(200);

type Key = (Scope, String);
type Pending = Arc<Mutex<Option<HashMap<u64, mpsc::Sender<Result<Value>>>>>>;

#[derive(Default)]
pub(crate) struct Pool {
    daemons: Mutex<HashMap<Key, Arc<Daemon>>>,
}

impl Pool {
    pub fn call(
        &self,
        state: &AppState,
        plugin: &Plugin,
        cmd: Cmd<'_>,
        method: &str,
        params: Value,
    ) -> Result<Value> {
        self.call_timed(state, plugin, cmd, method, params, CALL_TIMEOUT)
    }

    fn call_timed(
        &self,
        state: &AppState,
        plugin: &Plugin,
        cmd: Cmd<'_>,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value> {
        let key = (plugin.scope.clone(), plugin.manifest.id.clone());
        let daemon = self.ensure(state, plugin, cmd, &key)?;
        match daemon.call(method, params, timeout) {
            Ok(v) => Ok(v),
            Err(e) => {
                if !daemon.alive() {
                    self.remove_if_same(&key, &daemon);
                }
                Err(e)
            }
        }
    }

    pub fn stop(&self, scope: &Scope, id: &str) {
        let key = (scope.clone(), id.to_string());
        let removed = self.daemons.lock().unwrap().remove(&key);
        if let Some(d) = removed {
            d.stop();
        }
    }

    pub fn stop_all(&self) {
        let all: Vec<_> = self
            .daemons
            .lock()
            .unwrap()
            .drain()
            .map(|(_, d)| d)
            .collect();
        for d in all {
            d.stop();
        }
    }

    fn ensure(
        &self,
        state: &AppState,
        plugin: &Plugin,
        cmd: Cmd<'_>,
        key: &Key,
    ) -> Result<Arc<Daemon>> {
        // Re-verify consent and enabled state even on reuse; serialize spawn under the plugin lock.
        with_spec_redacted(state, plugin, cmd, &plugin.dir, |spec, redact| {
            let stale = {
                let mut map = self.daemons.lock().unwrap();
                match map.get(key) {
                    Some(d) if d.hash == plugin.hash && d.alive() => return Ok(Arc::clone(d)),
                    Some(_) => map.remove(key),
                    None => None,
                }
            };
            if let Some(d) = stale {
                d.stop();
            }
            let daemon = Arc::new(Daemon::spawn(&spec, plugin.hash.clone(), redact)?);
            let prev = self
                .daemons
                .lock()
                .unwrap()
                .insert(key.clone(), Arc::clone(&daemon));
            if let Some(old) = prev {
                old.stop();
            }
            Ok(daemon)
        })
    }

    fn remove_if_same(&self, key: &Key, target: &Arc<Daemon>) {
        let mut map = self.daemons.lock().unwrap();
        if map.get(key).is_some_and(|d| Arc::ptr_eq(d, target)) {
            map.remove(key);
        }
    }
}

impl Drop for Pool {
    fn drop(&mut self) {
        self.stop_all();
    }
}

pub(super) struct Daemon {
    hash: String,
    redact: Vec<String>,
    stdin: Mutex<Option<ChildStdin>>,
    proc: Mutex<Proc>,
    pending: Pending,
    next_id: AtomicU64,
    dead: Arc<AtomicBool>,
}

impl Daemon {
    pub(super) fn spawn(spec: &proc::Spec, hash: String, redact: Vec<String>) -> Result<Self> {
        let mut proc = Proc::spawn(spec)?;
        let (Some(stdin), Some(stdout)) = (proc.stdin.take(), proc.stdout.take()) else {
            proc.kill();
            return Err(Error::Other("Plugin process has no stdio pipes".into()));
        };
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let dead = Arc::new(AtomicBool::new(false));
        let p_read = Arc::clone(&pending);
        let d_read = Arc::clone(&dead);
        thread::spawn(move || read_loop(stdout, &p_read, &d_read));
        Ok(Self {
            hash,
            redact,
            stdin: Mutex::new(Some(stdin)),
            proc: Mutex::new(proc),
            pending,
            next_id: AtomicU64::new(1),
            dead,
        })
    }

    fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst)
    }

    pub(super) fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        if !self.alive() {
            return Err(self.closed_error(method));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut guard = self.pending.lock().unwrap();
            let Some(map) = guard.as_mut() else {
                drop(guard);
                return Err(self.closed_error(method));
            };
            map.insert(id, tx);
        }
        let frame = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        let write_res = {
            let mut guard = self.stdin.lock().unwrap();
            match guard.as_mut() {
                Some(stdin) => serde_json::to_writer(&mut *stdin, &frame)
                    .map_err(Error::from)
                    .and_then(|()| stdin.write_all(b"\n").map_err(Error::from))
                    .and_then(|()| stdin.flush().map_err(Error::from)),
                None => Err(Error::Other("Plugin stdin is closed".into())),
            }
        };
        if let Err(e) = write_res {
            if let Some(map) = self.pending.lock().unwrap().as_mut() {
                map.remove(&id);
            }
            self.dead.store(true, Ordering::SeqCst);
            return Err(Error::Other(format!("{method}: {e}")));
        }
        match rx.recv_timeout(timeout) {
            Ok(res) => res,
            Err(mpsc::RecvTimeoutError::Timeout) => {
                if let Some(map) = self.pending.lock().unwrap().as_mut() {
                    map.remove(&id);
                }
                self.stop();
                Err(Error::Other(format!("Plugin timed out on {method}")))
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                if let Some(map) = self.pending.lock().unwrap().as_mut() {
                    map.remove(&id);
                }
                Err(self.closed_error(method))
            }
        }
    }

    fn closed_error(&self, method: &str) -> Error {
        let proc = self.proc.lock().unwrap();
        let _ = proc.wait(STOP_GRACE);
        let tail = crate::processes::redact_str(&proc.stderr_after_exit(), &self.redact);
        let tail = tail.trim();
        if tail.is_empty() {
            Error::Other(format!("Plugin exited during {method}"))
        } else {
            Error::Other(format!("Plugin exited during {method}: {tail}"))
        }
    }

    pub(super) fn finish(self) -> String {
        self.stop();
        let proc = self.proc.lock().unwrap();
        crate::processes::redact_str(&proc.stderr_after_exit(), &self.redact)
    }

    fn stop(&self) {
        self.dead.store(true, Ordering::SeqCst);
        let _ = self.stdin.lock().unwrap().take();
        let proc = self.proc.lock().unwrap();
        if proc.wait(STOP_GRACE).is_none() {
            proc.kill();
            let _ = proc.wait(STOP_GRACE);
        }
        drop(proc);
        fail_all(&self.pending, "Plugin stopped");
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        self.stop();
    }
}

fn read_loop(stdout: std::process::ChildStdout, pending: &Pending, dead: &AtomicBool) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    loop {
        buf.clear();
        let read = (&mut reader).take(MAX + 1).read_until(b'\n', &mut buf);
        match read {
            Ok(0) => break,
            Ok(n) if n as u64 > MAX => {
                dead.store(true, Ordering::SeqCst);
                fail_all(pending, "Plugin response exceeded 8 MB");
                return;
            }
            Ok(_) => {
                let Ok(frame) = serde_json::from_slice::<Value>(&buf) else {
                    continue;
                };
                if frame.get("method").is_some() {
                    continue;
                }
                let Some(id) = frame.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                if let Some(tx) = pending
                    .lock()
                    .unwrap()
                    .as_mut()
                    .and_then(|map| map.remove(&id))
                {
                    let reply = if let Some(err) = frame.get("error").filter(|v| !v.is_null()) {
                        let msg = err["message"]
                            .as_str()
                            .unwrap_or("Plugin JSON-RPC error")
                            .to_string();
                        Err(Error::Other(msg))
                    } else {
                        Ok(frame.get("result").cloned().unwrap_or(Value::Null))
                    };
                    let _ = tx.send(reply);
                }
            }
            Err(_) => break,
        }
    }
    dead.store(true, Ordering::SeqCst);
    fail_all(pending, "Plugin closed stdout");
}

fn fail_all(pending: &Pending, msg: &str) {
    let Some(waiters) = pending.lock().unwrap().take() else {
        return;
    };
    for (_, tx) in waiters {
        let _ = tx.send(Err(Error::Other(msg.into())));
    }
}

#[cfg(test)]
mod tests {
    use std::env::consts::EXE_SUFFIX;
    use std::fs;
    use std::sync::Barrier;
    use std::time::Instant;

    use super::*;
    use crate::git::testutil::Sandbox;
    use crate::plugins;

    fn install_fake_tracker(sb: &Sandbox, id: &str, extra: &str) -> Plugin {
        let dir = sb.path(&format!("src-{id}"));
        fs::create_dir_all(&dir).unwrap();
        let bin = format!("fake_tracker{EXE_SUFFIX}");
        fs::copy(crate::testutil::fake_tracker(), dir.join(&bin)).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"{id}\"\nname = \"Fake\"\nversion = \"0.1.0\"\n\n[tracker]\nrun = [\"./{bin}\"]\n{extra}"
            ),
        )
        .unwrap();
        let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        plugins::list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|p| p.manifest.id == id)
            .unwrap()
    }

    #[test]
    fn concurrent_first_calls_share_one_daemon() {
        let sb = Sandbox::new();
        let plugin = install_fake_tracker(&sb, "concurrent", "");
        let pool = Pool::default();
        let key = (plugin.scope.clone(), plugin.manifest.id.clone());
        let barrier = Barrier::new(4);
        let daemons: Vec<Arc<Daemon>> = thread::scope(|s| {
            let handles: Vec<_> = (0..4)
                .map(|_| {
                    s.spawn(|| {
                        barrier.wait();
                        let d = pool.ensure(&sb.state, &plugin, Cmd::Tracker, &key).unwrap();
                        let res = d.call("tracker/verify", json!({}), CALL_TIMEOUT).unwrap();
                        assert_eq!(res["ok"], json!(true));
                        d
                    })
                })
                .collect();
            handles.into_iter().map(|h| h.join().unwrap()).collect()
        });
        for d in &daemons[1..] {
            assert!(Arc::ptr_eq(&daemons[0], d));
        }
    }

    #[test]
    fn call_fails_immediately_after_pending_is_closed() {
        let sb = Sandbox::new();
        let plugin = install_fake_tracker(&sb, "closed", "");
        let spec = plugins::spec(&sb.state, &plugin, Cmd::Tracker, &plugin.dir).unwrap();
        let daemon = Daemon::spawn(&spec, plugin.hash.clone(), Vec::new()).unwrap();
        // Simulate read_loop closing pending just before dead is observed by call().
        fail_all(&daemon.pending, "Plugin closed stdout");
        let started = Instant::now();
        let err = daemon
            .call("tracker/verify", json!({}), CALL_TIMEOUT)
            .unwrap_err();
        assert!(started.elapsed() < Duration::from_secs(5), "{err}");
    }

    #[test]
    fn timed_out_call_kills_and_evicts_daemon_and_stop_all_stops_pool() {
        let sb = Sandbox::new();
        let plugin = install_fake_tracker(&sb, "hang", "");
        let pool = Pool::default();
        let pid = || {
            pool.call(&sb.state, &plugin, Cmd::Tracker, "tracker/pid", json!({}))
                .unwrap()["pid"]
                .as_u64()
                .unwrap() as u32
        };

        let pid1 = pid();
        let err = pool
            .call_timed(
                &sb.state,
                &plugin,
                Cmd::Tracker,
                "tracker/hang",
                json!({}),
                Duration::from_millis(200),
            )
            .unwrap_err();
        assert!(err.to_string().contains("timed out"), "{err}");
        assert!(pool.daemons.lock().unwrap().is_empty());
        crate::testutil::eventually("timed-out tracker killed", || !crate::testutil::alive(pid1));

        let pid2 = pid();
        assert_ne!(pid2, pid1);

        pool.stop_all();
        assert!(pool.daemons.lock().unwrap().is_empty());
        crate::testutil::eventually("tracker stopped by stop_all", || {
            !crate::testutil::alive(pid2)
        });
    }

    #[test]
    fn secret_rotation_stops_pooled_tracker_daemon() {
        let sb = Sandbox::new();
        let plugin = install_fake_tracker(
            &sb,
            "rot",
            "\n[[secrets]]\nname = \"API_TOKEN\"\ntitle = \"Token\"\ndefault = \"initial\"\n",
        );
        let pid = || {
            sb.state
                .plugin_rpc
                .call(&sb.state, &plugin, Cmd::Tracker, "tracker/pid", json!({}))
                .unwrap()["pid"]
                .as_u64()
                .unwrap() as u32
        };

        let pid1 = pid();
        crate::secrets::save_plugin(
            &sb.state,
            &plugin.scope,
            &plugin.manifest.id,
            &[("API_TOKEN".into(), Some("rotated-token".into()))],
        )
        .unwrap();
        crate::testutil::eventually("tracker stopped on secret rotation", || {
            !crate::testutil::alive(pid1)
        });

        let pid2 = pid();
        assert_ne!(pid2, pid1);

        crate::secrets::save_plugin(
            &sb.state,
            &plugin.scope,
            &plugin.manifest.id,
            &[("API_TOKEN".into(), Some(String::new()))],
        )
        .unwrap();
        assert_eq!(pid(), pid2);
    }

    #[test]
    fn closed_error_and_finish_redact_secrets_from_stderr() {
        let sb = Sandbox::new();
        let secret = "super-secret-token-xyz";
        let dir = sb.path("src-leak");
        fs::create_dir_all(&dir).unwrap();
        let bin = format!("fake_hook{EXE_SUFFIX}");
        fs::copy(crate::testutil::fake_hook(), dir.join(&bin)).unwrap();
        fs::write(
            dir.join("plugin.toml"),
            format!(
                "detached = 2\nid = \"leak\"\nname = \"Leak\"\nversion = \"0.1.0\"\n\n\
                 [tracker]\nrun = [\"./{bin}\", \"boom\", \"{secret}\"]\n\n\
                 [[secrets]]\nname = \"API_TOKEN\"\ntitle = \"Token\"\nrequired = true\n"
            ),
        )
        .unwrap();
        let installed = plugins::install(&sb.state, &dir, &Scope::Global).unwrap();
        plugins::set_on(&sb.state, &installed, true).unwrap();
        plugins::accept(&sb.state, &installed).unwrap();
        crate::secrets::save_plugin(
            &sb.state,
            &installed.scope,
            &installed.manifest.id,
            &[("API_TOKEN".into(), Some(secret.into()))],
        )
        .unwrap();
        let plugin = plugins::list(&sb.state, None)
            .unwrap()
            .into_iter()
            .find(|p| p.manifest.id == "leak")
            .unwrap();

        let pool = Pool::default();
        let key = (plugin.scope.clone(), plugin.manifest.id.clone());
        let daemon = pool.ensure(&sb.state, &plugin, Cmd::Tracker, &key).unwrap();
        crate::testutil::eventually("crashed tracker exited", || !daemon.alive());
        let err = daemon
            .call("tracker/verify", json!({}), CALL_TIMEOUT)
            .unwrap_err()
            .to_string();
        assert!(err.contains("[redacted]"), "{err}");
        assert!(!err.contains(secret), "{err}");

        let spec = plugins::spec(&sb.state, &plugin, Cmd::Tracker, &plugin.dir).unwrap();
        let direct = Daemon::spawn(
            &spec,
            plugin.hash.clone(),
            crate::processes::redactions([secret]),
        )
        .unwrap();
        crate::testutil::eventually("direct tracker exited", || !direct.alive());
        let stderr = direct.finish();
        assert!(stderr.contains("[redacted]"), "{stderr}");
        assert!(!stderr.contains(secret), "{stderr}");
    }
}
