use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::TICK;
use crate::backend;
use crate::error::{Error, Result};
use crate::proc::{Proc, StderrSink};
use crate::state::Cancel;

const PROTOCOL_VERSION: &str = "2025-06-18";

type Waiters = Arc<Mutex<HashMap<u64, mpsc::Sender<Result<Value>>>>>;

pub(in crate::plugins) struct Server {
    proc: Proc,
    stdin: Mutex<Option<ChildStdin>>,
    pending: Waiters,
    dead: Arc<AtomicBool>,
    next_id: AtomicU64,
    pub(super) started_at: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing stdin lets a well-behaved stdio server exit cleanly before a kill.
        self.stdin.lock().unwrap().take();
        if self.proc.wait(Duration::from_millis(200)).is_none() {
            self.proc.kill();
        }
    }
}

impl Server {
    pub(super) fn start(
        spec: &crate::proc::Spec,
        sink: StderrSink,
        redact: Vec<String>,
        handshake: bool,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<Self> {
        Self::start_inner(spec, Some(sink), redact, handshake, timeout, cancel, stop)
            .map(|(s, _)| s)
    }

    pub(in crate::plugins) fn start_with(
        spec: &crate::proc::Spec,
        sink: Option<StderrSink>,
        redact: Vec<String>,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<(Self, Value)> {
        Self::start_inner(spec, sink, redact, true, timeout, cancel, stop)
    }

    fn start_inner(
        spec: &crate::proc::Spec,
        sink: Option<StderrSink>,
        redact: Vec<String>,
        handshake: bool,
        timeout: Duration,
        cancel: &Cancel,
        stop: &Cancel,
    ) -> Result<(Self, Value)> {
        if cancel.load(Ordering::SeqCst) || stop.load(Ordering::SeqCst) {
            return Err(Error::Cancelled);
        }
        let mut proc = match sink {
            Some(sink) => Proc::spawn_logged(spec, redact, sink)?,
            None => Proc::spawn_redacted(spec, redact)?,
        };
        let stdin = proc
            .stdin
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdin".into()))?;
        let stdout = proc
            .stdout
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdout".into()))?;
        let pending: Waiters = Default::default();
        let dead = Arc::new(AtomicBool::new(false));
        let reader_pending = pending.clone();
        let reader_dead = dead.clone();
        thread::Builder::new()
            .name("plugin-mcp-stdout".into())
            .spawn(move || read_stdout(stdout, reader_pending, reader_dead))?;
        let server = Self {
            proc,
            stdin: Mutex::new(Some(stdin)),
            pending,
            dead,
            next_id: AtomicU64::new(1),
            started_at: Instant::now(),
        };
        let init_result = if handshake {
            let init = json!({
                "protocolVersion": PROTOCOL_VERSION,
                "capabilities": {},
                "clientInfo": {"name": "detached", "version": env!("CARGO_PKG_VERSION")},
            });
            let res = server.request("initialize", init, timeout, cancel, Some(stop))?;
            server.notify("notifications/initialized", None)?;
            res
        } else {
            Value::Null
        };
        Ok((server, init_result))
    }

    pub(in crate::plugins) fn finish(self) -> String {
        self.stdin.lock().unwrap().take();
        if self.proc.wait(Duration::from_millis(200)).is_none() {
            self.proc.kill();
        }
        self.proc.stderr_after_exit()
    }

    pub(super) fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && self.proc.running()
    }

    fn write_line(&self, msg: &Value) -> Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard
            .as_mut()
            .ok_or_else(|| Error::Other("MCP server stdin is closed".into()))?;
        serde_json::to_writer(&mut *stdin, msg)?;
        stdin.write_all(b"\n")?;
        stdin.flush()?;
        Ok(())
    }

    fn notify(&self, method: &str, params: Option<Value>) -> Result<()> {
        let msg = match params {
            Some(p) => json!({"jsonrpc": "2.0", "method": method, "params": p}),
            None => json!({"jsonrpc": "2.0", "method": method}),
        };
        self.write_line(&msg)
    }

    pub(in crate::plugins) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &Cancel,
        stop: Option<&Cancel>,
    ) -> Result<Value> {
        if cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
            return Err(Error::Cancelled);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut waiters = self.pending.lock().unwrap();
            if self.dead.load(Ordering::SeqCst) {
                return Err(self.exit_error("MCP server is not running"));
            }
            waiters.insert(id, tx);
        }
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(e) = self.write_line(&msg) {
            self.pending.lock().unwrap().remove(&id);
            return Err(self.exit_error(&format!("Failed to write to MCP server: {e}")));
        }
        let deadline = Instant::now() + timeout;
        loop {
            if cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst)) {
                self.cancel_request(id);
                return Err(Error::Cancelled);
            }
            if backend::call_ended() {
                self.cancel_request(id);
                return Err(Error::Other(
                    "The agent exited before the call finished".into(),
                ));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                self.cancel_request(id);
                return Err(Error::Other(format!(
                    "MCP request {method} timed out after {}s",
                    timeout.as_secs().max(1)
                )));
            }
            match rx.recv_timeout(left.min(TICK)) {
                Ok(Ok(reply)) => {
                    if let Some(err) = reply.get("error") {
                        let msg = err["message"]
                            .as_str()
                            .map(str::to_owned)
                            .unwrap_or_else(|| err.to_string());
                        return Err(Error::Other(msg));
                    }
                    return Ok(reply.get("result").cloned().unwrap_or(Value::Null));
                }
                Ok(Err(e)) => return Err(self.exit_error(&e.to_string())),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => {
                    return Err(self.exit_error("MCP server disconnected"));
                }
            }
        }
    }

    fn cancel_request(&self, id: u64) {
        self.pending.lock().unwrap().remove(&id);
        let _ = self.notify("notifications/cancelled", Some(json!({"requestId": id})));
    }

    fn exit_error(&self, base: &str) -> Error {
        let tail = if self.proc.running() {
            self.proc.stderr()
        } else {
            self.proc.stderr_after_exit()
        };
        let tail = tail.trim();
        if tail.is_empty() {
            Error::Other(base.into())
        } else {
            Error::Other(format!("{base}: {tail}"))
        }
    }
}

fn read_stdout(stdout: std::process::ChildStdout, pending: Waiters, dead: Arc<AtomicBool>) {
    let mut reader = BufReader::new(stdout);
    let mut buf = Vec::new();
    let mut reason = "MCP server exited unexpectedly";
    loop {
        buf.clear();
        let Ok(n @ 1..) = (&mut reader)
            .take(crate::plugins::MAX + 1)
            .read_until(b'\n', &mut buf)
        else {
            break;
        };
        if n as u64 > crate::plugins::MAX {
            reason = "MCP server response exceeded 8 MB";
            break;
        }
        if let Ok(msg) = serde_json::from_str::<Value>(String::from_utf8_lossy(&buf).trim())
            && msg.get("method").is_none()
            && let Some(id) = msg.get("id").and_then(Value::as_u64)
            && let Some(tx) = pending.lock().unwrap().remove(&id)
        {
            let _ = tx.send(Ok(msg));
        }
        if buf.capacity() > 64 * 1024 {
            buf = Vec::new();
        }
    }
    dead.store(true, Ordering::SeqCst);
    let waiters: Vec<_> = pending.lock().unwrap().drain().map(|(_, tx)| tx).collect();
    for tx in waiters {
        let _ = tx.send(Err(Error::Other(reason.into())));
    }
}
