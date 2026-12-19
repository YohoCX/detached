use std::io::{self, BufReader, Write};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use crate::backend::{Answer, Exit, Mode, Setting, SettingAck, SteerAck, SteerOutcome};
use crate::error::{Error, Result};
use crate::proc::{self, GRACE, Proc};

pub(super) const WAIT: Duration = Duration::from_secs(5);
/// A turn's start may queue behind a loaded machine's work.
pub(super) const TURN_START: Duration = Duration::from_secs(60);
/// A turn's end waits this long for the limits; a later answer only updates them.
pub(super) const LIMITS: Duration = Duration::from_secs(2);

pub(super) enum Input {
    Frame(Value),
    Eof,
    Error(String),
    Prompt(Value, Option<Mode>),
    Steer(Value, SteerReply),
    Set(Setting, Option<SettingAck>),
    Cancel,
    StopTask(String),
    Answer(Value, Answer),
    Close,
}

/// Retains delivery ownership if the input queue or connection closes.
pub(super) struct SteerReply {
    ack: Option<SteerAck>,
    fallback: SteerOutcome,
}

impl SteerReply {
    pub fn new(ack: SteerAck) -> Self {
        Self {
            ack: Some(ack),
            fallback: SteerOutcome::Rejected,
        }
    }

    pub fn sent(&mut self) {
        self.fallback = SteerOutcome::Unknown;
    }

    pub fn disarm(&mut self) {
        self.ack.take();
    }

    pub fn resolve(mut self, result: SteerOutcome) {
        if let Some(ack) = self.ack.take() {
            ack(result);
        }
    }
}

impl Drop for SteerReply {
    fn drop(&mut self) {
        if let Some(ack) = self.ack.take() {
            ack(self.fallback);
        }
    }
}

pub(super) struct Transport {
    pub send: mpsc::Sender<Input>,
    pub recv: mpsc::Receiver<Input>,
    out: Option<mpsc::Sender<Value>>,
    proc: Arc<Proc>,
    next: u64,
}

impl Transport {
    pub fn spawn(
        spec: &proc::Spec,
        exit_guard: Option<proc::ExitGuard>,
        temp: Option<proc::AgentTemp>,
    ) -> Result<Self> {
        let mut proc = Proc::spawn_agent(spec, exit_guard, temp)?;
        let (Some(mut stdin), Some(stdout)) = (proc.stdin.take(), proc.stdout.take()) else {
            proc.kill();
            return Err(Error::Other("Codex has no pipes.".into()));
        };
        let proc = Arc::new(proc);
        let (send, recv) = mpsc::channel();
        let (out, write) = mpsc::channel::<Value>();
        let failed = send.clone();
        thread::spawn(move || {
            for frame in write {
                if serde_json::to_writer(&mut stdin, &frame).is_err()
                    || stdin.write_all(b"\n").is_err()
                {
                    let _ = failed.send(Input::Eof);
                    break;
                }
            }
        });
        let read = send.clone();
        thread::spawn(move || {
            let mut reader = BufReader::new(stdout);
            let mut buf = Vec::new();
            loop {
                match proc::read_line(&mut reader, &mut buf) {
                    Ok(Some(line)) => {
                        if let Ok(frame) = serde_json::from_str(&line)
                            && read.send(Input::Frame(frame)).is_err()
                        {
                            break;
                        }
                    }
                    Ok(None) => {
                        let _ = read.send(Input::Eof);
                        break;
                    }
                    Err(err) => {
                        let input = if err.kind() == io::ErrorKind::InvalidData {
                            Input::Error(err.to_string())
                        } else {
                            Input::Eof
                        };
                        let _ = read.send(input);
                        break;
                    }
                }
            }
        });
        Ok(Self {
            send,
            recv,
            out: Some(out),
            proc,
            next: 0,
        })
    }

    pub fn process_tree(&self) -> Option<crate::os::ProcessTree> {
        self.proc.process_tree()
    }

    pub fn write(&self, frame: Value) -> Result<()> {
        self.out
            .as_ref()
            .ok_or_else(disconnected)?
            .send(frame)
            .map_err(|_| disconnected())
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<u64> {
        self.next += 1;
        self.write(json!({"id": self.next, "method": method, "params": params}))?;
        Ok(self.next)
    }

    pub fn call(&mut self, method: &str, params: Value, deadline: Instant) -> Result<Value> {
        let id = self.request(method, params)?;
        while Instant::now() < deadline {
            match self
                .recv
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            {
                Ok(Input::Frame(f)) if f.get("method").is_none() && f["id"] == id => {
                    return response(&f).cloned().map_err(Error::Other);
                }
                Ok(Input::Frame(f)) if f.get("id").is_some() && f.get("method").is_some() => {
                    self.unknown(&f["id"])?;
                }
                Ok(Input::Eof) | Err(mpsc::RecvTimeoutError::Disconnected) => {
                    let exit = self.shutdown();
                    let why = exit.stderr.trim();
                    return Err(if why.is_empty() {
                        disconnected()
                    } else {
                        Error::Other(format!("Codex exited during {method}: {why}"))
                    });
                }
                Ok(Input::Error(why)) => {
                    let _ = self.shutdown();
                    return Err(Error::Other(why));
                }
                Ok(Input::Close) => {
                    return Err(Error::Other("Codex's host tools connection closed.".into()));
                }
                Err(mpsc::RecvTimeoutError::Timeout) => break,
                Ok(_) => {}
            }
        }
        Err(Error::Other(format!("Codex did not answer {method}.")))
    }

    pub fn unknown(&self, id: &Value) -> Result<()> {
        self.write(json!({
            "id": id, "error": {"code": -32601, "message": "Unsupported Codex request"}
        }))
    }

    pub fn shutdown(&mut self) -> Exit {
        drop(self.out.take());
        let status = self.proc.wait(GRACE).or_else(|| {
            self.proc.kill();
            self.proc.wait(GRACE)
        });
        Exit {
            code: status.and_then(|s| s.code()),
            stderr: self.proc.stderr_after_exit(),
        }
    }
}

impl Drop for Transport {
    fn drop(&mut self) {
        if self.out.is_some() {
            self.shutdown();
        }
    }
}

pub(super) fn response(frame: &Value) -> std::result::Result<&Value, String> {
    frame.get("result").ok_or_else(|| {
        frame["error"]["message"]
            .as_str()
            .unwrap_or("Codex returned an invalid response.")
            .into()
    })
}

pub(super) fn disconnected() -> Error {
    Error::Other("The connection to Codex closed.".into())
}
