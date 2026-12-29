use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::backend;
use crate::error::{Error, Result};
use crate::plugins::pipe::{self, Asks, Broken, HostFn, Incoming, MAX_ASKS, Outbox, RpcCall};
use crate::proc::{Proc, StderrSink};
use crate::state::Cancel;

const PROTOCOL_VERSION: &str = "2025-06-18";

type Waiters = Arc<Mutex<HashMap<u64, mpsc::Sender<Incoming>>>>;

pub(in crate::plugins) struct Server {
    proc: Proc,
    redact: Vec<String>,
    outbox: Arc<Outbox>,
    pending: Waiters,
    asks: Arc<Asks>,
    turn: Mutex<()>,
    dead: Arc<AtomicBool>,
    next_id: AtomicU64,
    pub(super) started_at: Instant,
}

impl Drop for Server {
    fn drop(&mut self) {
        // Closing stdin lets a well-behaved stdio server exit cleanly before a kill.
        self.outbox.close();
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
            Some(sink) => Proc::spawn_logged(spec, redact.clone(), sink)?,
            None => Proc::spawn_redacted(spec, redact.clone())?,
        };
        let stdin = proc
            .stdin
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdin".into()))?;
        let stdout = proc
            .stdout
            .take()
            .ok_or_else(|| Error::Other("MCP server has no stdout".into()))?;
        let outbox = Outbox::new(stdin)?;
        let pending: Waiters = Default::default();
        let asks = Arc::new(Asks::default());
        let dead = Arc::new(AtomicBool::new(false));
        let (r_pending, r_asks, r_outbox, r_dead) =
            (pending.clone(), asks.clone(), outbox.clone(), dead.clone());
        thread::Builder::new()
            .name("plugin-mcp-stdout".into())
            .spawn(move || read_stdout(stdout, r_pending, &r_asks, &r_outbox, r_dead))?;
        let server = Self {
            proc,
            redact,
            outbox,
            pending,
            asks,
            turn: Mutex::new(()),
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
        self.outbox.close();
        if self.proc.wait(Duration::from_millis(200)).is_none() {
            self.proc.kill();
        }
        self.proc.stderr_after_exit()
    }

    pub(super) fn alive(&self) -> bool {
        !self.dead.load(Ordering::SeqCst) && self.proc.running()
    }

    fn notify(&self, method: &str, params: Option<Value>) -> Result<()> {
        let msg = match params {
            Some(p) => json!({"jsonrpc": "2.0", "method": method, "params": p}),
            None => json!({"jsonrpc": "2.0", "method": method}),
        };
        self.outbox.send(&msg)
    }

    pub(in crate::plugins) fn request(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
        cancel: &Cancel,
        stop: Option<&Cancel>,
    ) -> Result<Value> {
        self.request_with_host(RpcCall::new(method, params, timeout, cancel), stop, None)
    }

    pub(in crate::plugins) fn request_with_host(
        &self,
        call: RpcCall<'_>,
        stop: Option<&Cancel>,
        host: Option<&mut HostFn<'_>>,
    ) -> Result<Value> {
        let cancelled =
            || call.cancel.load(Ordering::SeqCst) || stop.is_some_and(|s| s.load(Ordering::SeqCst));
        let stopped = || cancelled() || backend::call_ended();
        let _turn = call.take_turn(&self.turn, &stopped)?;
        if cancelled() {
            return Err(Error::Cancelled);
        }
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = mpsc::channel();
        {
            let mut waiters = self.pending.lock().unwrap();
            if self.dead.load(Ordering::SeqCst) {
                return Err(self.exit_error("MCP server is not running"));
            }
            waiters.insert(id, tx.clone());
        }
        if host.is_some() {
            self.asks.listen(id, tx);
        }
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": call.method, "params": call.params});
        let sent = self.outbox.send(&msg);
        let reply = sent.map(|()| pipe::wait(&rx, &self.outbox, call.timeout, &stopped, host));
        if let Ok(Err(_)) = &reply {
            let _ = self.notify("notifications/cancelled", Some(json!({"requestId": id})));
            if call.alone && !pipe::settles(&rx, &self.outbox) {
                self.dead.store(true, Ordering::SeqCst);
                self.proc.kill();
            }
        }
        self.asks.end(id);
        self.pending.lock().unwrap().remove(&id);
        pipe::refuse_rest(&rx, &self.outbox);
        let broken = match reply {
            Ok(Ok(Ok(reply))) => return pipe::without_secrets(result_of(&reply), &self.redact),
            Ok(Ok(Err(e))) => return Err(self.exit_error(&e.to_string())),
            Ok(Err(broken)) => broken,
            Err(e) => return Err(self.exit_error(&format!("Failed to write to MCP server: {e}"))),
        };
        Err(match broken {
            Broken::Stopped if cancelled() => Error::Cancelled,
            Broken::Stopped => Error::Other("The agent exited before the call finished".into()),
            Broken::TimedOut => Error::Other(format!(
                "MCP request {} timed out after {}s",
                call.method,
                call.timeout.as_secs().max(1)
            )),
            Broken::TooManyAsks => Error::Other(format!(
                "The plugin asked Detached more than {MAX_ASKS} times during {}",
                call.method
            )),
            Broken::Closed => {
                self.dead.store(true, Ordering::SeqCst);
                self.exit_error("MCP server closed its input")
            }
        })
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

fn result_of(reply: &Value) -> Result<Value> {
    match reply.get("error").filter(|e| !e.is_null()) {
        Some(err) => Err(Error::Other(
            err["message"]
                .as_str()
                .map_or_else(|| err.to_string(), str::to_owned),
        )),
        None => Ok(reply.get("result").cloned().unwrap_or(Value::Null)),
    }
}

fn read_stdout(
    stdout: std::process::ChildStdout,
    pending: Waiters,
    asks: &Asks,
    outbox: &Outbox,
    dead: Arc<AtomicBool>,
) {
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
            && !asks.take(&msg, outbox)
            && let Some(id) = msg.get("id").and_then(Value::as_u64)
        {
            asks.end(id);
            if let Some(tx) = pending.lock().unwrap().remove(&id) {
                let _ = tx.send(Incoming::Reply(Ok(msg)));
            }
        }
        if buf.capacity() > 64 * 1024 {
            buf = Vec::new();
        }
    }
    dead.store(true, Ordering::SeqCst);
    let waiters: Vec<_> = pending.lock().unwrap().drain().map(|(_, tx)| tx).collect();
    for tx in waiters {
        let _ = tx.send(Incoming::Reply(Err(Error::Other(reason.into()))));
    }
}
