//! Blocking line-delimited JSON-RPC 2.0 stdio client and lazy daemon pool for plugins.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use serde_json::{Value, json};

use super::pipe::{self, Asks, Broken, HostFn, Incoming, MAX_ASKS, Outbox, RpcCall};
use super::run::with_spec_resolved;
use super::{Cmd, MAX, Plugin, Scope};
use crate::error::{Error, Result};
use crate::proc::{self, Proc};
use crate::state::{AppState, Cancel};

pub(super) const CALL_TIMEOUT: Duration = Duration::from_secs(30);
const STOP_GRACE: Duration = Duration::from_millis(200);

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Channel {
    Tracker,
    Files(usize),
}

type Key = (Scope, String, Channel);
type Pending = Arc<Mutex<Option<HashMap<u64, mpsc::Sender<Incoming>>>>>;

fn channel_for(cmd: Cmd<'_>) -> Channel {
    match cmd {
        Cmd::Files(idx) => Channel::Files(idx),
        _ => Channel::Tracker,
    }
}

#[derive(Default)]
pub(crate) struct Pool {
    daemons: Mutex<HashMap<Key, Arc<Daemon>>>,
    turns: Mutex<HashMap<Key, Arc<Mutex<()>>>>,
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

    pub(crate) fn call_with(
        &self,
        state: &AppState,
        plugin: &Plugin,
        cmd: Cmd<'_>,
        call: RpcCall<'_>,
        host: Option<&mut HostFn<'_>>,
    ) -> Result<Value> {
        let key = (
            plugin.scope.clone(),
            plugin.manifest.id.clone(),
            channel_for(cmd),
        );
        let stopped = || call.cancel.load(Ordering::SeqCst);
        let turn = self
            .turns
            .lock()
            .unwrap()
            .entry(key.clone())
            .or_default()
            .clone();
        let _turn = call
            .alone
            .then(|| pipe::take_turn(&turn, &stopped))
            .transpose()?;
        if stopped() {
            return Err(Error::Cancelled);
        }
        let daemon = self.ensure(state, plugin, cmd, &key, call.cancel)?;
        match daemon.call_with(call, host) {
            Ok(v) => Ok(v),
            Err(e) => {
                if !daemon.alive() {
                    self.remove_if_same(&key, &daemon);
                }
                Err(e)
            }
        }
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
        let cancel = Cancel::default();
        self.call_with(
            state,
            plugin,
            cmd,
            RpcCall {
                method,
                params,
                timeout,
                cancel: &cancel,
                alone: false,
            },
            None,
        )
    }

    pub fn stop(&self, scope: &Scope, id: &str) {
        let removed: Vec<_> = {
            let mut map = self.daemons.lock().unwrap();
            let keys: Vec<_> = map
                .keys()
                .filter(|(s, pid, _)| s == scope && pid == id)
                .cloned()
                .collect();
            keys.into_iter().filter_map(|k| map.remove(&k)).collect()
        };
        for d in removed {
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
        cancel: &Cancel,
    ) -> Result<Arc<Daemon>> {
        // Re-verify consent and enabled state even on reuse; serialize spawn under the plugin lock.
        with_spec_resolved(state, plugin, cmd, &plugin.dir, cancel, |spec, redact| {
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
    outbox: Arc<Outbox>,
    proc: Mutex<Proc>,
    pending: Pending,
    asks: Arc<Asks>,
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
        let outbox = Outbox::new(stdin)?;
        let pending: Pending = Arc::new(Mutex::new(Some(HashMap::new())));
        let asks = Arc::new(Asks::default());
        let dead = Arc::new(AtomicBool::new(false));
        let (p_read, a_read, o_read, d_read) =
            (pending.clone(), asks.clone(), outbox.clone(), dead.clone());
        thread::spawn(move || read_loop(stdout, &p_read, &a_read, &o_read, &d_read));
        Ok(Self {
            hash,
            redact,
            outbox,
            proc: Mutex::new(proc),
            pending,
            asks,
            next_id: AtomicU64::new(1),
            dead,
        })
    }

    fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst)
    }

    pub(super) fn call(&self, method: &str, params: Value, timeout: Duration) -> Result<Value> {
        let cancel = Cancel::default();
        self.call_with(
            RpcCall {
                method,
                params,
                timeout,
                cancel: &cancel,
                alone: false,
            },
            None,
        )
    }

    pub(super) fn call_with(
        &self,
        call: RpcCall<'_>,
        host: Option<&mut HostFn<'_>>,
    ) -> Result<Value> {
        if !self.alive() {
            return Err(self.closed_error(call.method));
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut guard = self.pending.lock().unwrap();
            let Some(map) = guard.as_mut() else {
                drop(guard);
                return Err(self.closed_error(call.method));
            };
            map.insert(id, tx.clone());
        }
        if host.is_some() {
            self.asks.listen(id, tx);
        }
        let stopped = || call.cancel.load(Ordering::SeqCst);
        let frame =
            json!({"jsonrpc": "2.0", "id": id, "method": call.method, "params": call.params});
        let sent = self.outbox.send(&frame);
        let reply = sent.map(|()| pipe::wait(&rx, &self.outbox, call.timeout, &stopped, host));
        self.asks.end(id);
        if let Some(map) = self.pending.lock().unwrap().as_mut() {
            map.remove(&id);
        }
        let broken = match reply {
            Ok(Ok(reply)) => {
                pipe::refuse_rest(&rx, &self.outbox);
                return reply;
            }
            Ok(Err(broken)) => broken,
            Err(e) => return Err(Error::Other(format!("{}: {e}", call.method))),
        };
        self.stop();
        Err(match broken {
            Broken::Stopped => Error::Cancelled,
            Broken::TimedOut => Error::Other(format!("Plugin timed out on {}", call.method)),
            Broken::TooManyAsks => Error::Other(format!(
                "Plugin asked Detached more than {MAX_ASKS} times during {}",
                call.method
            )),
            Broken::Closed => self.closed_error(call.method),
        })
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
        self.outbox.close();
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

fn read_loop(
    stdout: std::process::ChildStdout,
    pending: &Pending,
    asks: &Asks,
    outbox: &Outbox,
    dead: &AtomicBool,
) {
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
                if asks.take(&frame, outbox) {
                    continue;
                }
                let Some(id) = frame.get("id").and_then(Value::as_u64) else {
                    continue;
                };
                asks.end(id);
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
                    let _ = tx.send(Incoming::Reply(reply));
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
        let _ = tx.send(Incoming::Reply(Err(Error::Other(msg.into()))));
    }
}

#[cfg(test)]
mod tests;
