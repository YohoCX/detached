//! JSON-RPC by lines, both ways: a call may ask Detached before it answers.

use std::collections::VecDeque;
use std::io::{self, BufRead, Write};

use serde_json::{Value, json};

use super::{State, read, run, tools};
use crate::{RpcError, mcp_init, rpc_reply};

pub trait Host {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
}

struct Pipe<R, W> {
    reader: R,
    writer: W,
    /// What came while a call waited for Detached, in its order.
    queued: VecDeque<Value>,
    calls: u64,
}

impl<R: BufRead, W: Write> Pipe<R, W> {
    fn write(&mut self, msg: &Value) -> io::Result<()> {
        self.writer.write_all(format!("{msg}\n").as_bytes())?;
        self.writer.flush()
    }

    /// `None` at the end, an error for a line that is not JSON.
    fn read(&mut self) -> Option<serde_json::Result<Value>> {
        let mut line = Vec::new();
        while line.trim_ascii().is_empty() {
            line.clear();
            if self.reader.read_until(b'\n', &mut line).ok()? == 0 {
                return None;
            }
        }
        Some(serde_json::from_slice(&line))
    }
}

impl<R: BufRead, W: Write> Host for Pipe<R, W> {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        self.calls += 1;
        let id = self.calls;
        let call = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        self.write(&call)
            .map_err(|why| format!("Detached cannot be asked: {why}"))?;
        loop {
            // A broken line may be the answer: to wait on would be to wait forever.
            let mut msg = self
                .read()
                .ok_or("Detached is gone")?
                .map_err(|why| format!("Detached's answer cannot be read: {why}"))?;
            if msg.get("method").is_some() {
                self.queued.push_back(msg);
            } else if msg["id"] == id {
                return match msg.get("error") {
                    Some(error) => Err(error["message"]
                        .as_str()
                        .map_or_else(|| error.to_string(), str::to_owned)),
                    None => Ok(msg["result"].take()),
                };
            }
        }
    }
}

/// What an answer to a person kept is not for agents.
#[derive(Default)]
struct States {
    person: State,
    agents: State,
}

fn dispatch(
    states: &mut States,
    host: &mut dyn Host,
    method: &str,
    params: &Value,
) -> Result<Value, RpcError> {
    let state = &mut states.person;
    match method {
        "initialize" => Ok(mcp_init("detached-http", params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools::list()})),
        "tools/call" => Ok(tools::call(&mut states.agents, host, params)),
        "files/read" => read::read(state, host, params).map_err(RpcError::internal),
        "files/run" => run::run(state, host, params).map_err(RpcError::internal),
        "files/complete" => read::complete(state, host, params).map_err(RpcError::internal),
        _ => Err(RpcError::method_not_found(method)),
    }
}

pub fn serve(reader: impl BufRead, writer: impl Write) {
    let mut states = States::default();
    let mut pipe = Pipe {
        reader,
        writer,
        queued: VecDeque::new(),
        calls: 0,
    };
    loop {
        let msg = match pipe.queued.pop_front() {
            Some(msg) => msg,
            None => match pipe.read() {
                Some(Ok(msg)) => msg,
                Some(Err(_)) => continue,
                None => return,
            },
        };
        let (Some(id), Some(method)) = (msg.get("id"), msg["method"].as_str()) else {
            continue;
        };
        let result = dispatch(&mut states, &mut pipe, method, &msg["params"]);
        if pipe.write(&rpc_reply(id.clone(), result)).is_err() {
            return;
        }
    }
}
