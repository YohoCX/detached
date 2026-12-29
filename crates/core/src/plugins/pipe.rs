//! What every JSON-RPC pipe to a plugin shares: its stdin, its turns, and what it asks during a call.

use std::io::Write;
use std::process::ChildStdin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::MAX;
use crate::error::{Error, Result};
use crate::state::Cancel;

pub(super) const MAX_ASKS: usize = 64;
const MAX_QUEUED: usize = 256;
const TICK: Duration = Duration::from_millis(50);
const SETTLE: Duration = Duration::from_secs(2);

/// Answers what a plugin asks during a call. A long one watches the call's cancel itself.
pub type HostFn<'a> = dyn FnMut(&str, Value) -> Result<Value> + 'a;

pub(crate) struct RpcCall<'a> {
    pub(crate) method: &'a str,
    pub(crate) params: Value,
    pub(crate) timeout: Duration,
    pub(crate) cancel: &'a Cancel,
    /// An ask does not name its call, so calls of a plugin that may ask go one at a time.
    pub(crate) alone: bool,
    /// While it holds, the call does not wait for its turn and ends as cancelled.
    pub(crate) gives_way: Option<&'a dyn Fn() -> bool>,
}

/// `reply` with no secret in the words it refuses with; a result is data and stays.
pub(super) fn without_secrets<T>(reply: Result<T>, redact: &[String]) -> Result<T> {
    reply.map_err(|e| match e {
        Error::Other(text) => Error::Other(crate::processes::redact_str(&text, redact)),
        e => e,
    })
}

impl<'a> RpcCall<'a> {
    pub(crate) fn new(
        method: &'a str,
        params: Value,
        timeout: Duration,
        cancel: &'a Cancel,
    ) -> Self {
        Self {
            method,
            params,
            timeout,
            cancel,
            alone: false,
            gives_way: None,
        }
    }

    /// Waits for the calls before this one.
    pub(super) fn take_turn<'t>(
        &self,
        turn: &'t Mutex<()>,
        stopped: &dyn Fn() -> bool,
    ) -> Result<Option<MutexGuard<'t, ()>>> {
        if !self.alone {
            return Ok(None);
        }
        loop {
            match turn.try_lock() {
                Ok(guard) => return Ok(Some(guard)),
                Err(TryLockError::Poisoned(e)) => return Ok(Some(e.into_inner())),
                Err(TryLockError::WouldBlock) => {}
            }
            if stopped() || self.gives_way.is_some_and(|gives| gives()) {
                return Err(Error::Cancelled);
            }
            thread::sleep(TICK);
        }
    }
}

pub(super) struct Ask {
    id: Value,
    method: String,
    params: Value,
}

pub(super) enum Incoming {
    Reply(Result<Value>),
    Ask(Ask),
    TooManyAsks,
}

/// Why a call ended without an answer.
pub(super) enum Broken {
    Stopped,
    TimedOut,
    TooManyAsks,
    Closed,
}

/// A plugin's stdin on its own thread, so one that does not read holds up no caller.
pub(super) struct Outbox {
    lines: Mutex<Option<SyncSender<Vec<u8>>>>,
    broken: Arc<AtomicBool>,
}

impl Outbox {
    pub(super) fn new(mut stdin: ChildStdin) -> Result<Arc<Self>> {
        let (tx, rx) = mpsc::sync_channel::<Vec<u8>>(MAX_QUEUED);
        let broken = Arc::new(AtomicBool::new(false));
        let failed = broken.clone();
        thread::Builder::new()
            .name("plugin-stdin".into())
            .spawn(move || {
                for line in rx {
                    if stdin.write_all(&line).and_then(|()| stdin.flush()).is_err() {
                        failed.store(true, Ordering::SeqCst);
                        return;
                    }
                }
            })?;
        Ok(Arc::new(Self {
            lines: Mutex::new(Some(tx)),
            broken,
        }))
    }

    pub(super) fn send(&self, frame: &Value) -> Result<()> {
        let line = serde_json::to_vec(frame)?;
        if line.len() as u64 >= MAX {
            return Err(Error::Other("Message to the plugin exceeded 8 MB".into()));
        }
        self.push(line)
    }

    fn push(&self, mut line: Vec<u8>) -> Result<()> {
        line.push(b'\n');
        let lines = self.lines.lock().unwrap();
        let sent = lines.as_ref().is_some_and(|tx| tx.try_send(line).is_ok());
        if sent {
            Ok(())
        } else {
            Err(Error::Other("Plugin does not read its input".into()))
        }
    }

    fn answer(&self, id: &Value, answer: Result<Value>) {
        let frame = match answer {
            Ok(result) => json!({"jsonrpc": "2.0", "id": id, "result": result}),
            Err(e) => error_frame(id, -32000, &e.to_string()),
        };
        // Not held to `MAX`: the body of a response may be larger.
        if let Ok(line) = serde_json::to_vec(&frame) {
            let _ = self.push(line);
        }
    }

    fn not_found(&self, id: &Value) {
        let _ = self.send(&error_frame(id, -32601, "method not found"));
    }

    /// Ends the plugin's input once what was sent is written.
    pub(super) fn close(&self) {
        self.lines.lock().unwrap().take();
    }
}

fn error_frame(id: &Value, code: i32, message: &str) -> Value {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}})
}

struct Listener {
    call: u64,
    tx: Sender<Incoming>,
    asks: usize,
}

/// The call that hears what the plugin asks.
#[derive(Default)]
pub(super) struct Asks(Mutex<Option<Listener>>);

impl Asks {
    pub(super) fn listen(&self, call: u64, tx: Sender<Incoming>) {
        *self.0.lock().unwrap() = Some(Listener { call, tx, asks: 0 });
    }

    pub(super) fn end(&self, call: u64) {
        self.0.lock().unwrap().take_if(|l| l.call == call);
    }

    /// Takes a line that is a request or a notification; false for an answer.
    pub(super) fn take(&self, frame: &Value, outbox: &Outbox) -> bool {
        let Some(method) = frame.get("method") else {
            return false;
        };
        let Some(id) = frame.get("id").filter(|id| !id.is_null()) else {
            return true;
        };
        let Some(method) = method.as_str() else {
            let _ = outbox.send(&error_frame(id, -32600, "method is not a string"));
            return true;
        };
        let mut slot = self.0.lock().unwrap();
        match slot.as_mut() {
            None => outbox.not_found(id),
            Some(l) if l.asks == MAX_ASKS => {
                let _ = l.tx.send(Incoming::TooManyAsks);
                *slot = None;
                let _ = outbox.send(&error_frame(id, -32000, "too many requests in one call"));
            }
            Some(l) => {
                l.asks += 1;
                let _ = l.tx.send(Incoming::Ask(Ask {
                    id: id.clone(),
                    method: method.to_owned(),
                    params: frame.get("params").cloned().unwrap_or(Value::Null),
                }));
            }
        }
        true
    }
}

/// Waits for the answer to a call, serving what the plugin asks meanwhile. The time the host takes
/// is not the plugin's.
pub(super) fn wait(
    rx: &Receiver<Incoming>,
    outbox: &Outbox,
    timeout: Duration,
    stopped: &dyn Fn() -> bool,
    mut host: Option<&mut HostFn<'_>>,
) -> std::result::Result<Result<Value>, Broken> {
    let mut deadline = Instant::now() + timeout;
    loop {
        if stopped() {
            return Err(Broken::Stopped);
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(Broken::TimedOut);
        }
        match rx.recv_timeout(left.min(TICK)) {
            Ok(Incoming::Reply(reply)) => return Ok(reply),
            Ok(Incoming::TooManyAsks) => return Err(Broken::TooManyAsks),
            Ok(Incoming::Ask(ask)) => {
                let Some(host) = host.as_deref_mut() else {
                    outbox.not_found(&ask.id);
                    continue;
                };
                let asked = Instant::now();
                let answer = host(&ask.method, ask.params);
                deadline += asked.elapsed();
                outbox.answer(&ask.id, answer);
            }
            Err(RecvTimeoutError::Timeout) if !outbox.broken.load(Ordering::SeqCst) => {}
            Err(_) => return Err(Broken::Closed),
        }
    }
}

/// Whether the plugin soon ends a call that nobody waits for, with its asks refused: one that goes on
/// would ask during the next call.
pub(super) fn settles(rx: &Receiver<Incoming>, outbox: &Outbox) -> bool {
    let deadline = Instant::now() + SETTLE;
    loop {
        match rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(Incoming::Ask(ask)) => outbox.not_found(&ask.id),
            Ok(Incoming::TooManyAsks) => {}
            Ok(Incoming::Reply(_)) => return true,
            Err(_) => return false,
        }
    }
}

/// Refuses the asks a call left unanswered, so the plugin does not wait for them.
pub(super) fn refuse_rest(rx: &Receiver<Incoming>, outbox: &Outbox) {
    for incoming in rx.try_iter() {
        if let Incoming::Ask(ask) = incoming {
            outbox.not_found(&ask.id);
        }
    }
}
